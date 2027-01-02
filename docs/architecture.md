# VeeCut Studio architecture

VeeCut Studio is an AI video editor written in Rust. Coding agents (OpenCode with a free model,
Claude Code, Codex and others) and a desktop editor work on the same project file. Built-in
recipes do the heavy lifting for each kind of video, so even a small free model only has to make
small decisions.

## Principles

- **Rust does the picture work.** ffmpeg only decodes, encodes and filters audio. Cutting,
  zooms, reframing, color, text, captions and transitions are drawn in Rust, so any stock ffmpeg
  from 5.1 on works, including builds without libass or drawtext (Homebrew's current build has
  neither).
- **Preview equals export.** The desktop preview and the final render use the same compositor
  and the same graphics code.
- **One project file, one Editor API.** `project.json` plus the ops in `ops.rs`. The CLI, the
  MCP server, the desktop editor and agents all change projects through the same ops.
- **Originals are never modified.** Assets are referenced by path; renders go to `outbox/`.
- **Nothing paid or uploaded without asking.** Groq transcription uses the user's free key; the
  default is local whisper.cpp.

## Crates

| Crate | Kind | Owns |
| --- | --- | --- |
| `crates/veecut-engine` | library | model, ops, media I/O, analysis, transcription, voice-overs, graphics, compositor, recipes, skills catalog and importer, look packs, workspace |
| `crates/veecut-studio` | library | the egui desktop editor; entry point `veecut_studio::run` |
| `crates/veecut` | binary | the `veecut` command: CLI, MCP server (`veecut mcp`), `veecut studio` |
| `crates/veecut-eval` | unpublished binary | fixture baselines, agent trials, escalation ladders and result reports |

## The user's workspace

`veecut init` turns any folder into a workspace:

```
my-videos/
  .veecut/workspace.toml   marks the workspace root
  inbox/                   raw recordings (never modified); `veecut sample` adds veecut-sample.mp4
  outbox/                  drafts and finals: <slug>-v1.mp4, <slug>-final.mp4
  projects/<slug>/         project.json, transcript.json, .history/ (undo and redo snapshots), .cache/,
                           media/ (files the clip tools made for it, each with <file>.made.json),
                           .project.lock (held while the project is written)
  my-style.toml            the user's style choices
  my-rules.md              lasting rules learned from the user's notes
  my-sounds/music/, my-sounds/sfx/
  footage/                 found and generated media, each file with <file>.source.json
  .veecut/find/            the last search (last.json) and its contact sheet (last.png)
  .veecut/beats/           the beats of songs, worked out once
  .veecut/higgsfield-jobs.json  Higgsfield jobs, pending and finished (prompt, model, price, project)
  .veecut/sfx/v3/          the generated sound kit
  .veecut/skills.lock      held while skills.lock.json is changed
  .agents/skills/          veecut and the built-in Arcade, Editorial, Skylight and Graphite looks
                           plus catalog, added and own skills
  .claude/skills/          the same skills for Claude Code
  AGENTS.md, CLAUDE.md,    tell every agent to use the veecut skill; VeeCut owns one marked block in each
  GEMINI.md
  .mcp.json, opencode.json, .codex/config.toml, .gemini/settings.json, .grok/config.toml, .pi/mcp.json
                           register `veecut mcp` with the coding agents that read them; VeeCut owns one
                           entry in each (see harnesses.md for readers and what was verified)
  skills.lock.json         catalog skills pinned to commits; added skills with source, SHA-256 and notes
  .env                     supported provider keys only (optional, never committed)
```

Global state lives in `~/.veecut/` (override with `VEECUT_HOME`): `config.toml`,
`catalog.json`, `higgsfield-spend.jsonl` (quoted spend across workspaces, rolling 24 hours)
`models/` (whisper models, the MODNet cut-out model and the voices), `programs/` (llama.cpp, which
runs one of the voice models), `speech/` (lines already spoken, for a month), `voices/` (the
person's own voice), `stickers/` and `text-styles.json` (their own stickers and text styles) and
`cache/cards/` (the pictures on Studio's cards, for one build).

Workspace `.env` loads only `GROQ_API_KEY`, `PEXELS_API_KEY`, `GITHUB_TOKEN`, `GEMINI_VOICE_KEY`,
`ELEVENLABS_API_KEY`, `PIXABAY_API_KEY` and `FREESOUND_API_KEY`. The last two are retained for
compatibility and have no consumer in this build. The Gemini key has a name of its own because
Gemini CLI reads `GEMINI_API_KEY` from the same file and would bill its work to it.
The values stay inside VeeCut and never enter its environment, so no agent or other program it
starts inherits them. A value the process already has, even an empty one, wins. `config::save_key`
writes one of those keys into `.env` (replacing its first live or commented-out line, owner-only on
Unix), `config::remove_key` takes its live lines out again, and `config::provider_key` returns a
saved one for the rest of the run ahead of the environment. Only Studio's Connections window saves
and removes keys. `config::given_key` leaves out a key that is just in the environment: it was set
for some other program, so it is no permission to send Groq the sound of a recording. Every other
parsed key is ignored with a warning naming only the key. `VEECUT_*`, `PATH`, loader and interpreter
controls come only from the inherited process environment; a workspace cannot choose the Higgsfield
executable, configuration home or spend ledger.

## Project model (`project.rs`, done)

- Times are seconds (f64) on the timeline; positions and sizes are fractions of the canvas.
- `tracks[0]` is the magnetic main track: clips play back to back, `normalize()` recomputes
  their starts, crossfades overlap the previous clip. A clip that changes places takes along what
  most of lies on it, and the words that begin in it (`ops/carry.rs`); music, and the words of a
  narration, stay.
- `voices.rs` is the one answer to who can be heard speaking, and when: `voices::all(p)`,
  `voices::of(p, asset)` and `heard_on`. Main clips, voices on audio tracks and `heard` overlays
  count; music, ducked beds, effects and muted clips do not. In a crossfade the later clip counts:
  the end of the earlier one is borrowed from after the cut. Captions, cuts, speed changes,
  suggestions, checks and `recipes::listen` all ask here.
- Other tracks keep absolute starts. See [Primitives](#primitives) for visual track order.
- Item bodies: `Clip` (an asset with its timing and treatment), `Text` (preset, style and
  position), `Caption` (words timed from item start), `Shape` and `Adjust`.
- Project files load as versions 1 through 5. Version 5 is written only when something it added
  is used: `canvas.backdrop`, `look.filter`, a LUT asset, `Track.locked`, `Item.group`, motion or
  effects on a main clip, one of the clip fields after `mask`, `Text.anim_loop` or `anim_secs`,
  `TextStyle.shadow`, `Shape.anim`, or a later variant of `Fx`, `TransitionKind`, `Blend`, `Anim` or
  `ShapeKind`. Those variants follow the older ones in each enum, because `needs_v5` compares by
  order; append new ones. Otherwise
  version 4 is written when `style_parts` records installed pack sources, version 3 when a marker
  has a region or target IDs, version 2 for applied styles, `Shape` or `Adjust`, non-default item
  motion, effects or blend, or text using `plain`, `tracking` or `weight`.
  With none of those fields the file saves as version 1. Older readers reject unfamiliar
  versions instead of dropping data.
- `Project::load` reads the version before anything else, so a file from a newer VeeCut gets the
  upgrade message even when its items would not parse. `Project::load_checked` also returns
  `Access::ReadOnly { field }` when saving would drop a key that is in the file; `field` is that
  key's JSON pointer. A known key written with its default value (`"markers": []`) does not count.
- `project.schema.json` beside `project.rs` is the JSON Schema of `Project`. A test compares it
  with the code, so a change to the saved format shows in review. Decide first whether
  `save_version` must report a higher version for the change, then accept it with
  `VEECUT_BLESS=1 cargo test -p veecut-engine project_schema_matches_its_snapshot`.
- Loading validates. `Project::load`, `load_checked` and `Workspace::load_project` refuse a
  file no render can use, with the path and the JSON pointer of the value: a canvas side that is
  not an even number from 16 to 8192, a clip speed outside 0.05 to 16, a negative volume or
  fade, a duration that is not above 0, an item that starts before 0 or ends past 24 hours, a
  loudness target outside what ffmpeg accepts, or a main track that is not first. The same
  bounds stop a bad op before it is saved. Marker times stay unbounded: -1 marks a note that is
  not on the timeline.
- JSON numbers load exactly (`serde_json` with `float_roundtrip`), so loading and saving a
  project without changing it writes the same bytes and adds no undo step.
- `KenBurns.smooth: bool` defaults to false for existing projects (linear interpolation).
  True applies clamped quintic smootherstep to both scale and focus in the shared transform.
  `KenBurns.phase: [f32; 2]` defaults to `[0, 1]`, with finite ordered values within 0..1.
  Slicing composes this phase range while retaining original scale/focus endpoints; evaluation
  interpolates phase before easing, preserving motion across splits, trims and cut-outs.
- `Project::source_to_timeline(asset, t)` maps a source time through the cuts.
- Format 5 numbers out of range are refused with the value's path (`in_range`). `Clip.heard` is
  for overlay clips only, and `move` clears it when a clip leaves an overlay track. A LUT asset is
  read by filters and never placed on a track. `Track.locked` and `Item.group` are for Studio:
  no op looks at them. `Clip.crop` counts in the source picture, and so do `focus`, zooms and Ken
  Burns points on a cropped clip. `ShapeMask` counts in the clip's own box.
- `footage::used_assets` includes a picture backdrop and the files filters read, so the rights
  check before a final render covers them.
- `faces` stores timestamped face boxes in source coordinates, keyed by asset id. Recipes set
  it through ops. Caption layout maps whole face boxes through the same crop and zoom as the picture.
  Old projects load without face data; make the first cut again to analyze them.
- `cameras` says who speaks when, keyed by asset id. For a recording that shows several people, or
  changes its own camera, `turns` go from one end to the other, each with the middle of the face to
  show, or none where VeeCut cannot tell who speaks. For one of several cameras of a talk `offset`
  is what to add to a second of the talk's sound to get the same moment of this recording, and
  `turns` are when its own person speaks. `status --json` gives the `offset` of each asset.
- Studio stores Auto-edit review items in `markers`, with `at = -1` and an
  `Auto-edit review: ` prefix. These unpinned notes survive ripple cuts. Dismiss sets `done`
  through ops; pending and dismissed states survive reopening, with in-session editor Undo.
  The words are all that is saved: `fix::of_line` knows the way out of a line again, also of one an
  older version wrote, and `fix::settled` when the project has by now what it missed. Such a line is
  not shown, and Undo brings it back.
- `fonts` lists font files, absolute or relative to the project folder like asset paths. Look
  packs register their fonts here; see [Skills and look packs](#skills-and-look-packs).
- Documentary additions (ideas and measurements from NextPhase Editor V1, see CREDITS.md):
  - `VideoKind::Documentary` (`documentary`): a talking head cut into a fast documentary.
  - `Clip.grade: Option<Treatment>`: a per-clip colour treatment applied to that clip's own
    picture before compositing (`look` natural/teal/mono/warm/cold/invert, `halftone` 0..1,
    `vignette` 0..1, optional `recolor` hue band to target hue). The project `look` still
    applies to the whole frame afterwards. The speaker's camera normally has no grade.
  - `TransitionKind` adds `negative`, `glitch`, `tiles`, `focus`, `whip`. Transitions work on
    main and overlay clips: on main it is from the previous clip, on an overlay it is how the
    clip enters over what is below. Only crossfade overlaps main clips; the rest are cut effects
    whose `duration` is the effect length (30 fps: flash 1 frame, negative 4, glitch 4, tiles 9,
    focus 9, whip 4). `TransitionKind::usual_length(fps)` has the length of every kind.
  - `Clip.mask: Option<Mask>` (`asset`, `offset`, `outline`): a mask video the size of the
    clip's asset, brightness = opacity, framed exactly like the clip, mask time = clip source
    time − `offset`; `outline` draws a white sticker edge (fraction of canvas height).
    `AssetRole::Mask` marks those videos.
  - `TextPreset` adds `keyword`, `chapter`, `shock`, `black_card`, `mega`. `mega` is drawn
    under the overlay tracks so a cut-out of the speaker stands in front of it.
    `TextPreset::default_anim()` is what `add_text` uses when no animation is given: `none` for
    `shock`, `black_card` and `mega` (they cut on hard), `fade` for the rest.
  - `CaptionMode::Reveal` keeps future words transparent even when `ink_on_light`
    switches white or near-white lettering to dark ink. Custom caption colours and
    mixed-colour highlights keep their colours. Numbers never get its thin accent face.
  - `Project.sources: BTreeMap<asset id, Source>`: provenance and licence of found files
    (`url`, `title`, `author`, `license`, `license_url`, `credit`, `provider`, `flag`,
    `flag_reason`, `approved`, `retrieved`). `Source::blocks_final()` = flagged and not approved.
    Add new records through ops (`{"op":"set","path":"/sources/asset-4","value":{...}}`). CLI and MCP
    `ops` refuse approving, changing `flag`/`flag_reason`, deleting or replacing a record, replacing
    `/sources` or replacing the whole project: approval is the user's step, through Studio's Sources
    tab or `veecut sources --approve` with an interactive terminal on stdin.

## Primitives

The timeline stays flat. Overlay tracks draw bottom to top above the main picture. Each overlay
item can be a clip, text, shape or adjustment layer. The project look runs on that picture, then
Text-track items and captions draw above it. The `mega` preset keeps its special draw order so
it can sit behind a cut-out of the speaker.

- Overlay clips, shapes and non-Mega text accept `motion` (keyed position, scale, rotation, opacity and
  `reveal`), ordered `effects` and `blend`. Effects operate on the item's pixels before blending.
  `glow` blooms bright pixels by default; setting `color` blurs the layer's alpha into a tinted halo behind it.
- A shape is one of `ShapeKind::ALL` with a fill or stroke. An adjustment layer applies its
  effects to the picture beneath it, in an optional frame. It uses normal blend and only the opacity
  channel of motion as the effect mix. Both belong on Overlay tracks.
- Text tracks and `mega` items can use keyframed motion but not effects or blend. Use the `plain`
  preset for glyphs without decoration or default animation; add `tracking` (em) and `weight` in
  the text style.
- Main-track clips accept motion and effects beside their zooms, Ken Burns and treatment, but not
  blend. Captions and audio accept none of the three.

One pose evaluator supplies both preview and export. Use `add_item` to place a complete primitive
on an existing track. See the [Editor API reference](../crates/veecut-engine/skill/reference/editor-api.md#add_item)
for JSON examples, parameter ranges and enum values.

## Editor API (`ops.rs`, done)

`cut_range`, `split`, `trim`, `move`, `delete`, `duplicate`, `add_clip`, `add_item`, `add_text`, `add_zoom`,
`set_speed`, `patch` (JSON merge patch on an item), `set` (JSON pointer on the project), `add_marker`,
`add_track`. `add_item` accepts a complete item and requires a new ID. `apply` and `apply_all`
are atomic and validate after each op. Every time in a batch means the project before the batch:
`ops/clock.rs` keeps where each stretch of it plays now, by the cuts and trims so far and by the
ids of the main clips, and moves the times of the next op along. `set`, and a `patch` of anything
but `start`, are written as given, so looks can plan their ops one after another. The JSON schema comes
from `schemars::schema_for!(Op)`. `crates/veecut/src/schema_cmd.rs` prints it for agents: one line
per op (fields, types, what is required, its meaning) and one per type, under 8 KB, or the full
JSON schema of one op with only the `$defs` it uses. Both are read from that schema. MCP returns
them as text without `structuredContent`, which some clients would add a second time.

`set_speed` keeps a clip's source range and changes its length by `ratio` = old speed / new speed.
On the main track every time on the other tracks and every marker goes through one map: unchanged
before the clip, scaled by `ratio` from the clip's start while it is on screen, and shifted with the
next clip after that. In a crossfade the later clip counts, as in `main_at`, and a scaled time never
passes the next clip's start. Both edges of an item go through the map, and so does each caption
word. What plays in step with the picture (`same_moment`, or role `Voice` on an audio track) is
split at the clip's edges instead and changes speed itself. Other footage and music keep their
speed, so they are cut or play on as far as the file lasts. Role `Sfx` keeps its length, and one
that runs over the clip's end keeps its distance to that cut. Motion keys, zooms and fades keep
their place in an item that changes length (`stretch`). Transition lengths never change, so going
back to the first speed restores the edit when nothing had to be cut or split.

Ops that cut, move or stretch time (`moves_time`) work on hard cuts. `ops/crossfades.rs` takes the
crossfades off the main track first (`Crossfades::lift`), which ends each earlier clip where the
later one starts, so no clip starts at another time and times mean the same on every track.
`put_back` lends the footage again where the end of the earlier clip is still there, bit for bit
when nothing near it changed. A crossfade whose end was cut out goes, because it would blend with
what was removed. Trimming the end of such a clip inside its crossfade makes that shorter, and
pulling it out takes the crossfade along. `derive` and `actions/timemap.rs` do the same.

A crossfade takes no time, wherever it comes from. A `patch` or `set` that gives a main clip another
`transition` goes through `one_cut` (`ops::blend`): the clip before it lends the footage and nothing
moves. Only a patch that also says `over_still` is taken as it is written, which is what `every_cut`
writes. Looks use `each_cut`.

A cut never leaves a sliver. `cut_range` puts an edge within half a frame of a main clip's edge on
that edge, and `split` one within a millisecond. `timemap::settled`, through which all actions cut and
change speed, also takes along what would be left of a clip when that is less than two frames.

`ops/beds.rs` lays music again after time was added or taken: `play_on` repeats a song for as long
as the picture lasts when it was repeated, or reached the end, before. Everything that changes time
uses it. Where time is put in, a voice of its own waits when it belongs to the pictures, after the
word it is in (`after_word`), and goes on with its captions when it tells the story.

Whatever adds something to an edit places it with `ops/place.rs`: `time_for` is when it starts and
how long it stays, so that it never runs on past the picture, and `free_track` the lowest track with
room above everything of its kind, or a new one. `added(base, next)` turns a finished copy into one
`AddTrack`, `AddItem` or `Set` for each new thing. Studio applies those, so what an agent changed in
between stays.

Phrase edits use `Transcript::find_phrase(&Project, &str) -> Result<Vec<PhraseMatch>>` and
`Transcript::cut_phrase(&mut Project, &str, Option<usize>) -> Result<PhraseCut>`.
Search matches consecutive transcript words kept on the playing timeline, ignoring case
and punctuation without substring or fuzzy matching. `near_phrase` finds the nearest words when
there are none: letters compared with contractions and numbers written out, one in five may differ
(`transcript/near.rs`). Callers offer them and never cut one by themselves. A removed intervening word breaks
the match; a cut between neighbouring words does not. Matches include 1-based occurrences,
word IDs, sentence context and source/timeline start/end seconds rounded to milliseconds.
`cut_phrase` requires one match or an explicit occurrence; missing and ambiguous matches
leave the project unchanged. It applies one `CutRange` through `ops::apply`, then the
command saves one undo step. Matching uses the transcript asset's main-track clips, or
its audio-track clips when the voice is separate; the cut ripples through every track.

`Transcript::speech_index` maps the current edit once. `SpeechIndex::search` returns
unrounded `SpeechRange` intervals and source-word indices, with limited context from
the same run of kept words. An empty field browses short lines. Nonempty searches and
`find_phrase` use the same normalized tokens and adjacency checks. Ordered word
midpoints allow a binary search into each source clip; out-of-order timings retain
the original scan. `Transcript::paths` lists the first recording, then additional
transcripts by filename, for Studio and word verification.

## Module contracts

Signatures other modules depend on. Owners may add more, but must not change these without
updating every caller.

### `media` (done)

`ffmpeg()`, `ffprobe()`, `ffmpeg_command()`, `run(&mut Command) -> Result<Vec<u8>>`,
`probe(&Path) -> Result<MediaInfo>`, `probe_export(&Path) -> Result<MediaInfo>` (local MP4 only),
`pcm_mono(&Path, sample_rate, Option<(start, end)>) -> Result<Vec<f32>>`,
`frame_rgba(&Path, t, max_width) -> Result<image::RgbaImage>`, `raise_open_file_limit()`.

The CLI and Studio call `raise_open_file_limit` first. macOS starts an app with 256 open files,
and every ffmpeg run inherits the limit; it goes up to 10,240 or the system's own maximum.

`ffmpeg()` refuses a version older than 5.1, the first whose limiter has `latency`, with an error
that names it, so `doctor`, Studio's readiness check and every command say the same.

`ffmpeg.rs` gets both programs for a computer that has none or only an old one, once a person asks:
Studio's **Get it** on the start screen, or `veecut doctor --ffmpeg`. The builds are pinned by
address, size and SHA-256 like every other download and go to `tools/ffmpeg-VERSION` in VeeCut's own
folder, which `media` looks at last. What `ffmpeg()` found is kept for the run and a miss is not, so
nothing has to be started again. There is no build for Linux, where the start screen copies the
command instead.

One rule says which streams of a file are read. The picture is the first video stream that is
not an attached picture (ffmpeg `V:0`), and the sound is the first audio stream (`a:0`). `probe`
describes those two, and every ffmpeg and ffprobe run that reads a picture or a sound names them
(`media::PICTURE`, `media::SOUND`, `media::picture_args`), so a file with a second video stream
or several audio tracks is decoded as the stream it was probed as. Cover art is not a picture.
Only the first sound stream is read. A killed `veecut` can still leave an ffmpeg child running;
nothing ties the children to their parent yet.

Pictures and sound keep the times the file gives them. `picture_args` decodes from the keyframe
before the time asked for, and each output frame takes the source frame on screen at its time. A
screen recorder stores no frame while nothing moves, so a cut inside such a stretch shows the
still, and the picture changes when the recording does. A picture that begins after the sound
shows its first frame until then. Past its last frame a video shows that one: `frame_rgba` and the
decoders hold it instead of failing, and `probe`'s duration stays the container's. At 0 nothing is
sought, or ffmpeg 9 leaves out the only frame of a JPEG. No frame from
a clip's out point on is shown. `media::IN_TIME` fills a sound that begins late, and any gap in
it, with silence, in the mix and in `pcm_mono`. A clip whose source has no sound there at all is
silent in the mix.

### `render`

```rust
pub enum Quality { Draft, Final }
pub struct RenderOptions { pub width: u32, pub height: u32, pub range: Option<(f64, f64)>, pub quality: Quality, pub audio: bool, pub replace_existing: bool }
impl RenderOptions { pub fn for_canvas(canvas: &Canvas, quality: Quality) -> Self }
pub struct Progress { pub stage: &'static str, pub done: f64, pub total: f64 }
pub struct ExportReport { pub path: PathBuf, pub duration: f64, pub width: u32, pub height: u32, pub frames: u64, pub seconds_taken: f64,
                          pub loudness: Option<qa::Loudness> /* the finished file's, measured on its audio alone */ }

/// Renders the project to an MP4 (H.264 + AAC). Returning false from `progress` cancels.
/// Refuses an `out` that is any project asset (same canonical path or file identity). Encodes in a
/// hidden folder beside `out` and renames onto `out` only after success; failure or cancel removes
/// only that folder.
/// `for_canvas` permits replacement. Studio, recipe drafts, automatic CLI/MCP drafts and
/// every CLI/MCP range set `replace_existing` to false, including a race at publication.
pub fn export(project: &Project, project_dir: &Path, out: &Path, opts: &RenderOptions,
              progress: &mut dyn FnMut(&Progress) -> bool) -> Result<ExportReport>;
/// The same, and twice a second the frame it is on, for a window that shows it.
pub fn export_shown(/* the same */, show: &mut dyn FnMut(&tiny_skia::Pixmap)) -> Result<ExportReport>;
/// About how large a file will be; `encoder()` names the encoder. A guess from talking heads: x264 keeps
/// the quality and not the size.
pub fn estimated_bytes(encoder: &str, size: [u32; 2], fps: f64, seconds: f64, quality: Quality) -> Option<u64>;
/// One fully composited frame (video, color, graphics, captions) at timeline time `t`.
pub fn render_frame(project: &Project, project_dir: &Path, t: f64, width: u32, height: u32) -> Result<tiny_skia::Pixmap>;
/// The same frame and the box of each item on it, in canvas fractions, back to front.
pub fn render_review_frame(/* the same */) -> Result<(tiny_skia::Pixmap, ItemBoxes)>;
pub fn render_draft_frame(/* the same */) -> Result<(tiny_skia::Pixmap, ItemBoxes)>; // clips start at the keyframe before t; for dragging
/// Composited frames from `from` onward at the canvas frame rate, for playback.
pub struct FrameStream;
impl FrameStream { pub fn new(project: &Project, project_dir: &Path, from: f64, width: u32, height: u32) -> Result<Self>; }
impl Iterator for FrameStream { type Item = Result<(f64, tiny_skia::Pixmap)>; }
/// The project's mixed audio as 48 kHz stereo 16-bit WAV.
pub fn mix_audio(project: &Project, project_dir: &Path, out_wav: &Path, range: Option<(f64, f64)>, normalize: bool) -> Result<()>;
/// The sound alone, as .mp3, .m4a or .wav: the mix and loudness a video of the same range gets. An
/// .m4a holds the same samples as that video's sound.
pub fn export_sound(project: &Project, project_dir: &Path, out: &Path, range: Option<(f64, f64)>, replace_existing: bool,
                    progress: &mut dyn FnMut(&Progress) -> bool) -> Result<ExportReport>;
pub fn preview_mix(project: &Project, project_dir: &Path, range: Option<(f64, f64)>) -> Result<PreviewMix>;
/// The runs, in order, that leave the preview mix in `dir/mix.wav`: ffmpeg, and first the clean-up of voices.
impl PreviewMix { pub fn commands(self, dir: &Path) -> Result<Vec<Command>>; }
// Export and preview share one filter graph. Clips that never overlap share a lane: each is cut or
// padded with silence to the exact sample where the next one starts and the lane is concatenated,
// so a mix sums a few lanes instead of one silence-padded stream per clip (mixing time used to grow
// with clips × length). Overlapping clips, such as crossfades, take another lane. The tail pads
// only up to the edit's length, because an endless `apad` after amix over concat can spin in ffmpeg 9.
// Every lane lasts to the end of the mix: ffmpeg 9 ended some mixes with the first `amix` input that did.
// Where a clip begins with what the clip before it still plays under their crossfade, the sound
// blends only until there (`overlaps`), or the first word would be heard twice. After a clip that is
// `over_still` nothing of the clip before it is heard past the cut.
// The voice and the ducked music reach the side-chain compressor in fixed 1,024-sample frames
// (`asetnsamples`); fed whatever frames the threads delivered, ducked mixes differed run to run.
// One run opens at most 100 files and its clips take at most 28,000 characters, so hundreds of clips
// mix under macOS's 256 open files and Windows' 32,767-character commands. Where ffmpeg is a batch
// file, such as a package manager's launcher, cmd.exe ends a command at 8,191 characters, and the
// whole command of a run stays below that. Longer edits first sum the
// most crowded `Bus` in batches, each into a float file that the last run mixes
// like any clip. Clips start and end on whole samples, and a test holds a batched mix to within one
// 16-bit step of a single run.
/// Maps a normalized source rectangle through the compositor's crop, focus and zoom.
pub fn canvas_rect(clip: &Clip, src: (u32, u32), canvas: (u32, u32), local: f64, duration: f64, rect: Rect) -> Rect;
```

Export mixes the sound (the mix and its loudness passes) on its own thread while the frames
render into a silent file; `audio::add_sound` then joins them with a stream copy of the picture.
Each video decoder reads up to two frames ahead on a thread of its own (a scrub, which may jump
anywhere next, reads one), and finished frames reach the encoder through a two-frame queue on
another thread, so ffmpeg decodes and encodes while the next frame is composed. Loudness is
measured with ffmpeg's `ebur128`: the readings of a loudnorm analysis pass to 0.1, about six
times faster, since that pass also runs loudnorm's whole limiter. Where loudnorm's linear mode
would apply, a `volume` filter applies the same gain (checked sample for sample); only a mix that
needs compression goes through loudnorm. A failed mix stops the export at the next progress
tick; Cancel works while it waits for the sound. On an M5 MacBook a 90 s 1080×1920 draft
section takes 12.3 s (14.4 s before the read-ahead and `ebur128`, 19.1 s with the single-pass
encode before that) with the same picture, frame for frame. There the export is bound by the
processor, mostly x264 and its RGBA-to-YUV conversion. Progress reports the `video` stage first,
then `audio` while the sound finishes. A final `publish` callback checks for cancellation
after encoder flush, muxing and peak checks, immediately before renaming the finished file.
An export works in a `.veecut-export-*` folder and holds the lock in it. A killed one leaves the
folder behind; the next export to the same place removes every such folder whose lock is free.
Without a lock to ask (files 0.2.0 left, drives without locks) only what nobody wrote to for a
day goes.
Where macOS cannot rename without replacing (exFAT and FAT drives), a draft first takes its name
with a new empty file, which only one writer can create, and then replaces that.
An export that is finished and cannot get its name, as on Windows while a player has the earlier
file open, is saved beside it (`NAME-2.mp4`), and the error says so. Where the finished file itself is
held it stays in its `.veecut-export-*` folder, which the error names; a file `kept` in there keeps the
next export from removing it.
Studio labels these stages "Making the picture", "Finishing the sound" and "Saving".
After a click on Stop, Studio shows "Stopping" until the worker returns.
Export measures the finished file's loudness once, without decoding the picture, and
`qa::check_with(path, report.loudness)` reuses it, so the check after an export decodes only
the picture. The look's grade runs in parallel row bands; a test compares it byte for byte with
the per-pixel reference. `VEECUT_TIMINGS=1` makes export print one line per stage to stderr
(audio, measured alongside the video; video with time spent waiting for decoders, composing
and waiting for the encoder; post, which includes joining the sound). The
ignored test `render::smoke::compose_bench` prints milliseconds per composed frame and a hash of
the frames for one feature at a time (`cargo test -p veecut-engine --release -- --ignored
compose_bench --nocapture`).

Frames are drawn in RGB. Every export converts them to BT.709 in TV range and tags the file as
that (`media::BT709`); left to choose, ffmpeg writes BT.601 pixels without a tag, and players show
other greens and skin tones than the preview. Sources are read by their own tag. An untagged one
is BT.709 when it is at least 1280 wide or over 576 high and BT.601 below, as players take it.
`media::picture` asks ffprobe what a file's picture needs (its alpha plane, its colours), once per
process for each file, and `media::picture_args` puts the answer in the decode.

HDR video (HLG and PQ, as phones record it) is decoded to 16-bit RGBA and becomes SDR in Rust
(`render/hdr.rs`), so preview, export and thumbnails agree and every ffmpeg gives the same
picture; ffmpeg's own `scale` converts HDR only from version 8. A white page in HDR, 203 cd/m²,
becomes SDR white, BT.2020 colours become BT.709, and light above 90% of white bends towards
white instead of clipping. Letterbox bars get their colour after the conversion.

Crop/zoom resizing uses `fast_image_resize`'s Rayon feature. Its horizontal and vertical
convolution passes share a reusable worker pool; filtering, crop coordinates and alpha
handling stay the same. ffmpeg already frames each clip at its largest planned zoom, so
even frames outside a punch-in need resizing back to the output size. Parallelizing that
existing resize avoids a second framing policy or a cheaper filter. Decoder and encoder
processes still run alongside it.

Measured on 2026-12-11, Apple M5 (10 cores, 16 GiB), ffmpeg 9.0.2, default draft H.264:
20 s / 600 frames, 1280x720 source into 1080x1920, two 1.2x punch-ins. Both binaries used
the repository's optimized dev profile (engine opt-level 1, dependencies 3), based on
`d61ec99`. Each column is the median of three sequential renders of the same saved project;
no concurrent build or test ran. `/usr/bin/time -l` includes CLI QA and child processes.

| Measurement | Serial resize | Parallel resize |
| --- | ---: | ---: |
| Compose | 5.84 s | 3.06 s |
| Decode | 1.60 s | 1.63 s |
| Encoder writes | 0.62 s | 0.65 s |
| Export stages combined (audio + video + post) | 9.93 s | 7.22 s |
| Whole CLI wall time, including QA | 10.20 s | 7.65 s |
| Maximum resident set size | 1377.92 MiB | 1377.80 MiB |
| Peak memory footprint | 55.17 MiB | 55.58 MiB |

Compose fell 47.6%; whole-command wall time fell 25.0%, with no peak-RSS increase.
Compose runs were 5.83/5.86/5.84 s before and 2.98/3.06/3.16 s after. All 600 decoded
export frames had identical `framemd5` hashes. The decode tests also compare one-worker
and four-worker paths without zoom and with a fractional zoom, on opaque and transparent
patterns, allowing at most 1/255 per channel. Existing preview/stream pixel-identity,
grade-reference and clip/mask alignment tests pass.

To repeat, build both revisions with the same profile and keep separate binaries. Create
the fixture once, using local transcription (the sine is deliberately not speech), then
reuse that project for both binaries. The recipe adds no punch-ins to this source; the
explicit ops below exercise the resize throughout the clip:

```sh
veecut init /tmp/veecut-resize-bench
ffmpeg -hide_banner -loglevel error \
  -f lavfi -i testsrc2=size=1280x720:rate=30:duration=20 \
  -f lavfi -i sine=frequency=440:sample_rate=48000:duration=20 \
  -c:v libx264 -preset veryfast -crf 18 -pix_fmt yuv420p -c:a aac -shortest \
  /tmp/veecut-resize-bench/inbox/testsrc2.mp4
veecut --workspace /tmp/veecut-resize-bench edit --kind talking-head-short \
  --name resize-bench --no-render testsrc2.mp4
# Use the slug printed by edit:
project=resize-bench-YYYY-MM-DD
veecut --workspace /tmp/veecut-resize-bench ops -p "$project" \
  '[{"op":"add_zoom","at":4,"duration":3,"scale":1.2,"ease":0},{"op":"add_zoom","at":12,"duration":3,"scale":1.2,"ease":0}]'
# Run this loop with each binary; compare medians, not the fastest run:
binary=/path/to/veecut
for run in 1 2 3; do
  VEECUT_TIMINGS=1 /usr/bin/time -l "$binary" \
    --workspace /tmp/veecut-resize-bench render -p "$project"
done
```

Synthetic media and benchmark outputs stay under `/tmp`, outside git and backups.

#### Clip tools (project format 5)

`render_at` draws them, so the preview, playback and export agree. A project that uses none of
them composes the same bytes as before.

- One clip's layer, in order: crop (before the fit, in `render/decode.rs`; `focus`, zooms and
  `ken_burns` still count in the whole source), green screen (`grade_key.rs`), colour, the mask,
  mirroring, the shape (`layer.rs`, drawn once and kept).
- `Mask.blur` above 0 keeps the background and blurs it (`Work::blur_behind`). The person's pixels
  weigh nothing in that blur, so no glow of their colours stands around them, and the layer stays
  opaque. At 0 the mask is the layer's opacity (`Clip::cut_out`).
- Colour is one 33-point table per tune and filter (`grade_lut.rs`), read with tetrahedral
  interpolation; a `.cube` file is copied point for point when nothing else is mixed in. Only the
  picture is coloured, not the bars beside it. Sharpening is a pass of its own. The project's
  filter goes over the whole frame after its look, before the vignette. Stickers, shapes, texts and
  logos that lie over all footage are drawn after it (`draw_over`), so they keep their colours.
- A main clip with a backdrop, motion, effects, an animation, a key or a shape is composed as a
  whole frame (`draw_composed`): backdrop, then the picture. A crossfade mixes two such frames, and
  a fade takes the whole one to black. A clip that is held still for a transition is drawn on its
  last frame (`Frame::last_of`). In a crossfade that happens when the next clip is `over_still`.
  A picture that covers the canvas skips all of it. Motion
  keys that scale above 1 decode the clip larger, up to twice.
- The blurred backdrop is the same decoded picture, shrunk to half to an eighth of the canvas,
  blurred and enlarged again around the picture (`backdrop.rs`).
- Animations are one function of how far something has come in (`graphics/timing.rs`); leaving
  runs it backwards. Loops fit a whole number of rounds into the time between, so they start and
  end at rest. Plain text and meters still ignore the old animations unless `anim_secs` is set, and
  text with keys ignores all of them unless it is.
- The ignored test `render::compose::tests::tool_bench` times each tool on real footage
  (`VEECUT_BENCH_VIDEO=clip.mp4`).
The mix has four buses. `Voice` is speech that follows the project's `voice_cleanup` (a high-pass
and `afftdn`, whose 25 ms delay is cut off again), `OwnVoice` speech whose clip has its own `clean`,
`Ducked` goes down under both and `Dry` does neither. Speech is every clip on the main track, role
`Voice` anywhere and a `heard` overlay clip of a recording (role `Source`). Other overlay clips that
are `heard` play as they are. A mix of a part collects 50 ms past its end, because `afftdn` looks
ahead. A clip that `atempo` touches reads a quarter of a second more than it plays, because the
filter keeps the last moment to itself.

### `sound`

What a clip's sound can go through, beside the mix.

- **Clean-up** (`clean.rs`). `Clip.clean` lays a cleaned-up copy of the recording over the recording
  by that amount. The copy: RNNoise (the `nnnoiseless` crate, model inside) on each channel, then an
  80 Hz high-pass, a de-esser and a 2.5:1 compressor. The last two are judged against the speech
  within three seconds, so quiet and loud recordings get the same treatment, and the loudness stays.
  It is made in pieces of 30 s on four threads, each with three seconds around it that are thrown
  away, and kept as `.cache/clean-<recording>-<first piece>-<end piece>.pcm` (raw 16-bit stereo,
  11.5 MB a minute). A file that covers a clip is used whatever its name says beyond that, so
  trimming and another amount cost nothing. Files nobody played for two weeks go when the next one
  is made. It takes about 0.4 s for a minute on an M6 Mac mini.
- A piece that begins after the end of the recording ends the file, whatever length the project gives
  the clip: 5.8 MB a piece would fill a disk. The mix pads what is missing with silence.
- A preview starts it as a child of its own (`__clean-voice`, answered by `sound::serve`, the second
  call in every `main`) before ffmpeg, so Stop ends it and nothing waits for it on the UI thread. A
  program that does not call `serve`, such as a test, cleans up before the mix starts. Anybody can
  type that command too, so the child refuses inside an agent run and writes only files with these
  names right in a `.cache` folder.
- `voice_cleanup` stays the project's default. RNNoise is made for speech: it took a cheering crowd
  at a rocket launch down by 18 dB, where the old filter takes 0.1. A person chooses it per clip.
- **Voices** (`voice.rs`). `Clip.voice` as ffmpeg filters that every build has. Deep and High shift
  the pitch with `asetrate` and give the length back with `atempo`, together with the clip's speed.
  Each keeps its words within a frame of where they were and its loudness within 3 dB.
- **Recording** (`record.rs`, feature `microphone`, through `cpal`, which the editor's playback uses
  already). `Recording::start` opens a microphone and writes a 48 kHz mono WAV, at the microphone's
  own rate first when it cannot do 48 kHz. `level` is for a meter, `pause` for breaks and for the
  count-in, during which the microphone is open already. Dropped without `stop`, it leaves no file.
  The header is written anew every second, so `recover` can finish a take that a crash cut off. A
  take with sound that cannot be saved stays as `.recording-*`, the error says where, and `recover`
  tries again. It discards only zero-byte files and leaves unreadable recordings alone. FFmpeg
  converts to a temporary WAV beside the recording before VeeCut gives it its final name.
  macOS gives an app without permission silence and no error, so `problem` tells after one second of
  perfect silence. `headphones` says whether the voice would be recorded together with the video;
  it is for a warning, never a refusal. `next_file` and `place` put a take in the project's
  `media/` folder and on its voice track. Studio's Info.plist has the text macOS shows when it asks.
  Agents cannot record: `veecut record` refuses inside an agent run and without a terminal, and is no
  MCP tool.

### `graphics`

```rust
pub struct Graphics;
impl Graphics {
    /// Loads the bundled fonts (OFL, in crates/veecut-engine/assets/fonts) and system fonts.
    pub fn new() -> Self;
    /// Loads each new file in `project.fonts` once; missing files are skipped. Call it before
    /// drawing or measuring a project that may use look-pack fonts.
    pub fn load_project_fonts(&mut self, project: &Project, project_dir: &Path);
    /// Draws visible Text-track items (except Mega) and captions above the graded picture.
    pub fn draw(&mut self, project: &Project, t: f64, pixmap: &mut tiny_skia::PixmapMut);
    /// Draws Mega separately so a masked overlay can cover it.
    pub fn draw_behind(&mut self, project: &Project, t: f64, pixmap: &mut tiny_skia::PixmapMut);
    /// Draws one item into a premultiplied RGBA layer. Without a pose, evaluates the item's keys.
    pub fn draw_text_item(&mut self, canvas: &mut image::RgbaImage, project: &Project,
                          item: &Item, text: &Text, t: f64, pose: Option<Pose>);
    pub fn font_families(&self) -> Vec<String>;
    /// The `position` that keeps a text item where it is drawn at rest, for a drag to start from.
    pub fn text_position(&mut self, canvas: &Canvas, item: &Item, size: (u32, u32)) -> Option<Point>;
    /// Caption page bounds and placement decisions, shared with draw. Word-pop bounds include
    /// its maximum animated size. Hidden pages report the box that could not be placed.
    pub fn caption_placement_at(&mut self, project: &Project, t: f64) -> Option<CaptionPlacement>;
    pub fn caption_placements(&mut self, project: &Project) -> Vec<CaptionPlacement>;
    /// Borrow the cached placements without sorting or cloning them.
    pub fn caption_placements_iter<'a>(&'a mut self, project: &Project) -> impl Iterator<Item = &'a CaptionPlacement> + 'a;
}
/// Area clear of platform buttons and captions for this canvas, normalized.
pub fn safe_area(canvas: &Canvas) -> Rect;
/// Totals and at most `limit` examples: pages smaller than the style asks for, safe-area clamps,
/// fallback-slot pages, hidden pages, unchecked pages and detection gaps.
pub fn caption_report(graphics: &mut Graphics, project: &Project, limit: usize) -> CaptionReport;
/// The same after an edit, with what it means in plain words, or `None` when the captions only
/// went along with it.
pub fn caption_news(graphics: &mut Graphics, before: &Project, after: &Project, limit: usize) -> Option<(CaptionReport, Vec<String>)>;
/// Texts and pictures of `items` that lie on a detected face, each with the op that moves it off.
pub fn covered_faces(project: &Project, items: &[String]) -> Vec<CoveredFace>;
/// The nearest place for a picture of this size where `item` covers no face.
pub fn clear_frame(project: &Project, item: &Item, frame: Rect) -> Rect;
```

Captions prefer one slot across the edit, clear of detected face boxes and on-screen text.
With `captions.fixed`, which Studio sets when somebody picks a place or drags them, every page stays at
`position` whatever is under it (`FaceFit::Kept`).
Where no slot is clear for all pages, `one_height` looks for the height at which the letters of the most
pages are clear, zoomed shots included, without the room for their shadow. The other side of the face has
to be better for more than one page in twenty. A page that is still obstructed moves on its own side
first, then takes fewer lines, then gets down to 0.77 of its size, and only then goes to the other side,
at the largest size that fits, within one canvas pixel. `caption_reframes` with `steady` takes the zooms
back that keep a page from the height of the others: a recipe does that when it finishes, and the actions
for the size, the look and the shape do (`actions::captions::in_one_place`), which say so. A zoom somebody
asks for is not taken back. Face/text fitting stops at 0.025 of the canvas height
(or the existing fitted size if smaller). Already-clear pages keep their layout. If no band
fits, the page stays hidden; recipe finalization then tries reframing, with the face as far inside the
picture as it was and at most 1.3 times as large, and saves a Needs review
note if that still fails. Missing detections are unchecked, never clear.
Pages stay 0.02 of the height further from a text where there is room. All pages that are there with one
title share one height (`beside_titles`), so they do not jump around it, and a page that would have no
place only because a title is just coming or going (0.35 s) may touch it. Stickers and small pictures in a
corner count as obstacles too, but never hide a page: it gets down to 0.7 of its size beside one and then
lies on it.

People in still pictures and in footage over the speaker count too. `recipes::faces` looks for them in
the parts a video shows, each file once, before a recipe makes captions and in `Edit::find_faces`; an
empty list in `faces` says that somebody looked. A page that has no room beside such a face stays at
its size where it covers the least (`FaceFit::Kept`), and small faces move no caption.

`add_text` without a `position`, and `add_clip` with only the size of its `frame`, choose their
place when the op applies (`graphics/clear.rs`) and store it: the usual place, or the nearest one
clear of the faces seen in that time, of the captions as they are drawn then, and of the texts,
stickers and pictures over the video. So captions stay where they are when something is added;
they move aside only for a text that somebody put on them, or when no place is left. A text whose
size nobody chose gets up to 40 % smaller to find room, but a title, a hook and an end card stay at least
1.15 times as large as the captions, and 0.03 of the height away from them where they can. Where a title
or an end card would lie on a face, it also tries Anton in capitals (`NARROW`), which needs fewer lines
and may be 0.82 of that size, since its capitals are taller. A shape
without a fill takes only the room of its lines, so the bars of a cinema screen are no place. The
forehead is a worse place than the hair and a better one than the eyes, the mouth or the captions.
`clear_of` keeps a text off writing in the picture too, and near its old place when only its words changed.
`mega` words get the head: their lower half stands behind it, and they fill 0.92 of the width.
Studio's cards, `veecut do` and stickers use the same places (`clear_text`, `layers`).

**Writing in the picture** (`recipes/writing.rs`). For a tutorial 16 frames, spread over the video, are
looked at in parts of 16 by 6 pixels at 480 pixels width: a part with many sharp steps from light to dark
has letters on it. When most frames have a main shade (a page or a window, no camera) and more than a
fifth of them have writing where captions go, `make_room` puts the captions at the top, or, when that is
written on as well, makes the screen 0.84 of its size (`motion` on every main clip, a soft backdrop) and
puts the captions under it. One line has room there, so larger letters mean shorter pages (`has_room`).
In another shape captions under the picture get smaller until none of their pages reaches into it.
`fill_again` takes that back before another shape. `between` gives the blocks
of writing for the time of one title. Nothing of it is saved but the result.

**Hidden text** (`hide/`, `Project::hidden`, format 6). `hide_text` covers names, links, @names, email
addresses, phone numbers or typed words in recordings. `read.rs` reads a picture with Vision on a Mac
(revision 2 on the processor: the newer one needs half a minute to get ready and can fail) and with
Windows.Media.Ocr on Windows; both take one picture at a time, 0.16 s for a screen on an M5. Windows
skips short words that stand alone and misreads faint ones. `again.rs` cuts out what has edges as of
letters and was not read or is faint, without the profile picture beside it, and writes it in three sizes,
three to five times in a row; two copies have to say the same. On a Mac only short words in capitals are
read again. Vision now and then answers in Cyrillic letters, which become the Latin ones they look like.
So `mod.rs`
reads about three times a second where something moves and follows each line by its pixels from frame to frame
in between (`follow`, `shift`). A frame on which most lines are lost, or much changed without scrolling
(a fade, a zoom, another page), is read at once. A new line is followed back to the last read, a lost one
stays covered until the next. What three lines did is what the page did: a line that this takes out of the
picture is gone, and not the one that looks like it elsewhere, and one that is not seen where it should be
is under something, such as a bar that stays on top. What moves alone is also looked for sideways. Nine minutes of a busy screen take about five minutes, once: the text is
kept in the project's `.cache/text`, and a new name then takes seconds. That file holds what the screen
said, like a transcript, and stays on the computer.
`find.rs` decides what is a name: a known first name with the words after it
(`assets/names/first-names.txt`), or a page that spells it twice ("Syra Velasco @syra-velasco-4kQx",
"/in/syra-velasco-1a2b") or says "· 3rd" behind it. Each name is then looked for everywhere, a wrong
letter in six allowed, also cut off and inside links. Names of up to four letters have none to spare, so
letters that readers mix up count as the same there. Other lines that could be names are reported and not
covered. The places are kept by asset in source time, packed into one line of text for each recording. `fewer` joins
places only while the cover stays about as large as its text.
`render/compose.rs` covers them in `layer`, right after decoding, which everything a clip is drawn by goes
through, with the mean colour of the place: a blur can be undone. An older build would show them, so a
project with `hidden` has format 6, which it refuses. Recordings added later and files the clip tools make
are not read by themselves (`unread`); every export warns about them, and the hand-off to other editors
says that it has no covers.

**Captions in the picture** (`writing::has_captions`). Recorders and other editors put captions into the
picture, and a second set over them cannot be read. A talking head or a tutorial is looked at 24 times
while somebody talks, each time twice, 1.2 s apart. Sharp letters in the lower half, at one height and
around the middle, in half of the looks, which change in a third of them, are captions: the recipe then
adds none and says so. A short that cuts the sides off a wide recording cuts off its captions too, so it
gets its own.

**Lines and sizes** (`graphics/wrap.rs`). Every caption page is set in the size the style asks for. Its
letters keep to the safe width up to size 0.045 and use nearly the whole width from 0.055 on. A page
gets smaller by itself only when one word is wider than that, or when a face or text leaves it less
room. A page whose old lines (as many letters as `max_chars` and the old width hold) are at most three,
without a word left over or two that fit side by side, keeps them, so older edits look the same. All
others get as few lines as fit, about as wide as each other, that end between phrases. `Graphics::pieces`
measures the words. `captions::settle` chooses the size for a whole edit where a recipe, a look or
"bigger captions" makes new pages: the largest up to the one asked for at which all but one page in
twenty are drawn in it, or at most 8% smaller, with pages of one line where faces leave little room. Long
words take it down to 0.6 of what was asked for, faces to 0.75. A size that somebody sets stays as it is.

**No box behind words** (`graphics/contrast.rs`). Unboxed words whose outline does not separate them
from anything sample 64 points behind them. Where more than six are too close to the letters (3:1) they
get an outline, dark or light. With `ink_on_light`, white words turn dark only where nothing dark is
behind them either. Title, Quote, Counter and Kinetic have such an outline always, so they look the
same in front of every shot. On a white page (three quarters of the points) outlined light letters get a
soft dark glow under the outline, and a text with the Glow effect a soft shade behind it (`shade_behind`).

Highlight mode reserves its accent color for the current spoken word. Reveal
mode shapes the full page once, holds its first baseline across clear pages, and shows each word
in its final position.


### `transcribe`

```rust
pub enum Provider { Groq, Local }
pub struct TranscribeOptions { pub provider: Option<Provider>, pub language: Option<String>, pub model: Option<String>, pub cpu_only: bool }
/// Auto provider: Groq when the person gave VeeCut its key (given_key), else local whisper.cpp. Models download on first
/// use to ~/.veecut/models from whisper.cpp's Hugging Face repo at a pinned commit, with size and
/// SHA-256 checked; a `<model>.sha256` marker records the verified file so later runs check size only.
pub fn transcribe(media: &Path, asset_id: &str, opts: &TranscribeOptions, progress: &mut dyn FnMut(&str), cancel: &Stop) -> Result<Transcript>; // error NoSpeech when nobody speaks
pub fn status() -> Vec<String>; // one line per provider: ready or what is missing
pub fn check_groq_key(key: &str) -> Result<bool>; // asks Groq with its model list; sends no audio
```

A model collects in `<model>.<digest>.part` and gets its name after the check. A download that was
stopped, killed or cut off goes on from that file the next time. A server that says nothing for
30 s ends it with an error, and `cancel` ends it at once: the network has a thread of its own.
`models/download.lock` lets one VeeCut download at a time, and other `.part` files nobody wrote to
for a day are removed.

Local transcription runs on the CPU when `cpu_only` is set, when `VEECUT_LOCAL_CPU_ONLY=1`, or when
`CODEX_SANDBOX` is set: Codex's macOS seatbelt denies the Metal device, and whisper.cpp would
otherwise crash the process while loading the model.

The model runs in a child process (`transcribe/isolated.rs`): VeeCut starts itself again with
`__speech-model`, which `serve_speech_model`, the first call in every `main`, answers. whisper.cpp
calls `abort` when one of its own checks fails, and that would close an open editor. The check known
to fail is in its word timing, for a window that moves on by less than 0.16 s; upstream fixed it in
[#4096](https://github.com/ggml-org/whisper.cpp/pull/4096), after the version whisper-rs 0.16 ships.
A child that dies is started again without that step, then on the CPU. A program that never calls
`serve_speech_model`, such as a test, runs the model itself.

Settings that differ from whisper.cpp's own, measured on six recordings of 2 to 9 minutes, five in
Taglish:

- No text carries over from one half minute to the next. With it, one recording became the same
  phrase 58 times over its last minute, another lost 60% of its words, and it took about 30% longer.
- In a long recording the model now and then stops writing full stops, for minutes: 740 of 1312 words of
  one lesson had none around them. Such stretches are heard again after a few lines that have them,
  and only lend their marks and capitals to the words (`transcribe/marks.rs`), so no word or time
  changes. That took all 740 away for about 10 s more on 10 minutes. Where marks are missing for
  another reason, `analyze::whole_sentences` goes by pauses and by words that begin a sentence.
- The language comes from up to five places along the recording, not from its first half minute. A
  trace of Tagalog in English means Taglish: told English, the model translates the Tagalog parts,
  and told Tagalog it writes both as spoken.

### `speak`

```rust
pub enum Engine { Phonon /* English, in process */, Zonos /* Filipino and eight more, llama-server */, Gemini, ElevenLabs, Higgsfield /* for credits */ }
impl Engine { pub fn key(self) -> Option<&'static str>; pub fn company(self) -> Option<&'static str>; pub fn is_free(self) -> bool; }
pub enum State { Ready, Download { bytes: u64 }, NeedsKey { name: &'static str } }
pub struct Voice { pub id: String, pub name: String, pub about: &'static str, pub engine: Engine, pub languages: Vec<&'static str>, pub state: State, pub credit: Option<&'static str> }
pub fn voices() -> Vec<Voice>; // a few stat calls: cheap enough for a list on screen
pub fn voices_for(text: &str) -> Vec<Voice>; // those that speak its language, first the one it gets when nobody chooses
pub fn language(text: &str) -> &'static str; // its code, one of LANGUAGES
pub fn voices_in(language: &str) -> Vec<Voice>;
impl Voice { pub fn sample(&self) -> Option<Sample>; } // Bundled(&[u8]) or File(PathBuf), to hear it before a download
pub struct Speak { pub text: String, pub voice: Option<String> /* name or id */, pub language: Option<String>, pub speed: f64 /* 0.5 to 2 */, pub download: bool /* the person agreed */, pub credits: Option<f64> /* what the person agreed to pay */ }
pub struct Spoken { pub wav: PathBuf, pub transcript: Transcript, pub seconds: f64, pub voice: Voice, pub review: Vec<String> /* sentences to listen to */ }
pub struct NeedsDownload { pub voice: String, pub bytes: u64 } // travels inside anyhow::Error; downcast_ref::<NeedsDownload>()
pub struct NeedsCredits { pub voice: String, pub credits: f64 } // the same, for a voice of Higgsfield without an agreed price
pub fn price(request: &Speak, cancel: &generate::Stop) -> Result<Option<f64>>; // None costs nothing; slow, sends the words to Higgsfield
pub fn refresh_voices() -> Result<()>; // asks Higgsfield at most once a day, only when connected; slow. voices_are_old() says whether it would
pub fn find_voice(name: &str) -> Option<Voice>; // by name or id; a name both have is the free one
pub fn speak(request: &Speak, progress: &mut dyn FnMut(&str), cancel: &generate::Stop) -> Result<Spoken>; // slow: call it off the UI thread
/// One undo step: the clip on the track named "Voice" at `at` or after the last voice-over, music under it ducked, and
/// caption pages at its times when asked. Returns the clip id.
pub fn add_voice_over(ws: &Workspace, project: &mut Project, dir: &Path, spoken: &Spoken, at: Option<f64>, captions: bool) -> Result<String>;
pub fn save_my_voice(recording: &Path, consent: bool) -> Result<()>; // 10 to 60 s of the person's own voice; refused without consent
pub fn my_voice() -> Option<PathBuf>;
pub fn remove_my_voice() -> Result<()>;
```

The script is cut into sentences (`text.rs`), and each is said, looked at and listened to
(`record.rs`). A line that came out silent, far too long or too short is said again with another seed.
So is one in which whisper hears over 20% other letters, when a whisper model is here already: the
check never downloads one and never uses Groq. After three more tries the best one stays and its text
goes to `review`. Every line is trimmed and brought to about -20 dBFS, because the lines of one voice
come out up to 15 dB apart. The word times are those heard, moved onto the typed words letter by
letter (`times.rs`), so captions keep the script's spelling; without a listener they follow the
length of the words and the pauses in the sound. Paid voices get a paragraph at a time and are asked
again only for silence or a wrong length.

Numbers, dates and prices are said in the language of their sentence by `zyphra-textnorm`. Taglish
sentences take the English rules, with every Filipino word kept out of them ("1 pa" is no pascal),
and pesos are rewritten first, because those rules do not know them. The models want whole words in
lower case, so capitals of five letters and more are lowered, and "i-" before an English verb is
written "ee-" for ZONOS3-Mini, which reads it as the English letter otherwise.

`speak` is where an agent is stopped, so every way to a voice-over has the same rules. In an agent run
it refuses a voice of a service with a key (`voices::refuse_paid` names a free one) unless
`[voices] agents_may_pay` is on, also when the person saved that voice for every script. An agent that
VeeCut started has nobody to ask, so its `download` counts for nothing and it gets `NeedsDownload`;
the agent of an outside MCP client can ask its person.

The voices of Higgsfield (`speak/higgsfield.rs`) are the ones of the account, from
`higgsfield voices list`, kept for a day in `higgsfield-voices.json` in VeeCut's home and listed only while it
is connected. `speak` is the one place that spends: it quotes the lines it has not read yet, all at once,
checks them against the person's limits, and stops with `NeedsCredits` until `Speak::credits` is that total.
`price` is `speak` without credits. So a saved voice, a request, a recipe or an agent cannot pay by accident,
and every surface asks in its own way: a button, a dialog, `--yes`, or `credits` over MCP. Each line is one
job of `generate`, read once: a wrong length or other words go to `review`, not to a second paid reading.
Its jobs and recordings are in a room of their own, `higgsfield-voices/` in VeeCut's home, laid out
like a workspace. A line whose job is there and did not fail is resumed or taken from disk, whatever
happened to VeeCut meanwhile. Word times come from the listener, as for Gemini.

Requests to a voice follow no redirect, because ureq would take `x-goog-api-key` and `xi-api-key`
along, and the ones to the server on this computer ignore proxy settings (`speak::client`).

Lines are cached in `speech/` by voice, model and text, so a script with one new sentence has that
one said. Models and programs come from pinned addresses through `download.rs`, which transcription
uses too: size and SHA-256 are checked, and a download goes on where it stopped, by itself until eight
connections in a row brought nothing. The files of a voice count to 100% once, together ("Voice
download 40%").

`llama-server` runs only while lines are spoken (`zonos.rs`). It listens on 127.0.0.1 on a random
port, wants a key made for that run (in its environment, not on its command line), and gets no
`LLAMA_*` or `GGML_*` settings. On Unix a small shell in its process group kills it when VeeCut dies;
on Windows its job object does. When it dies itself, VeeCut starts it once more without the graphics
chip. It is ended before whisper listens, so the two models are never in memory together. There is no
llama.cpp build for Intel Macs, so they have the English voices only.

### `analyze`

```rust
pub struct CutSettings { pub min_silence: f64, pub pad: f64, pub remove_fillers: bool, pub remove_retakes: bool,
                         pub remove_told_twice: bool, .. }
pub enum CutReason { Silence, Filler, Stutter, FalseStart, Retake }
/// `again`: when a line or a whole answer that is said twice is said the second time.
pub struct Removal { pub start: f64, pub end: f64, pub reason: CutReason, pub text: String, pub review: bool, pub again: Option<f64>, .. }
pub struct CutPlan { pub keep: Vec<(f64, f64)>, pub removed: Vec<Removal> } // source seconds
/// A line of five or more words said again straight after it, with at most fillers in between, is an earlier take and
/// is cut. It needs a pause between the takes and a human pace, which a speech model stuck on one phrase does not have.
pub fn plan_cuts(transcript: &Transcript, pcm: &[f32], sample_rate: u32, settings: &CutSettings) -> CutPlan;
pub fn silences(pcm: &[f32], sample_rate: u32, threshold_db: f32, min_len: f64) -> Vec<(f64, f64)>;
pub struct Beats { pub tempo: f64, pub beats: Vec<f64>, pub downbeats: Vec<f64>, pub onsets: Vec<f64> }
pub fn beats(pcm: &[f32], sample_rate: u32) -> Beats;
/// Index of the loudest speaker per window, for multi-mic podcasts: (start, speaker), and for how much
/// of the talk one microphone leads. That is near 0 when all of them heard the same.
pub fn speaker_turns(tracks: &[Vec<f32>], sample_rate: u32, min_shot: f64) -> (Vec<(f64, usize)>, f64);
/// Largest face about every half second (at most 2,400 samples), in source coordinates.
pub fn face_track(path: &Path, range: (f64, f64)) -> Result<Vec<FaceSample>>;
/// Everybody in a recording, shot by shot: `Shot { from, to, people }`, `Person { faces, mouth }`.
/// Faces come from YuNet (`face.rs`), each half second on four threads; the mouths from ten pictures a
/// second (`people.rs`): how much the mouth changed since the picture before, less what the head did.
pub fn watch(path: &Path, range: (f64, f64), stop: &Stop) -> Result<Watched>;
/// Median center of the detected boxes, used for crop focus.
pub fn focus(faces: &[FaceSample]) -> Option<Point>;
pub struct Highlight { pub start: f64, pub end: f64, pub score: f32, pub title: String, pub reason: String }
/// `keep` is the keep list of a `plan_cuts`: a clip is measured by what it plays. With
/// `said` (`Transcript::about`) each clip has one of those moments.
pub fn highlights(transcript: &Transcript, keep: &[(f64, f64)], min_len: f64, max_len: f64, count: usize, said: &[(f64, f64)]) -> Vec<Highlight>;
/// How well a line can be the first thing somebody hears or reads: 0 for "Did it?" and "That is why.".
pub fn stands_alone(text: &str) -> f64;
/// Sentences by their end marks; a breath in the middle ends nothing. Long stretches without marks
/// are taken apart where a sentence most likely begins.
pub fn whole_sentences(transcript: &Transcript) -> Vec<Sentence>;
/// Words worth emphasizing in captions: numbers, money, names, strong words.
pub fn emphasis(words: &[TranscriptWord]) -> Vec<bool>;
```

### `derive`: the clip tools

Tools that need a new file or a look at the footage: freeze, reverse, speed ramps, steady, a clip's
sound on its own, a crop that follows the subject, and the beats of a song.

```rust
pub struct Job<'a> { pub ws: &'a Workspace, pub dir: &'a Path, pub stop: &'a Stop, pub progress: &'a mut dyn FnMut(f64) }
/// `said` is one plain line without a full stop, `items` the new and changed clips, the one to select first.
pub struct Made { pub project: Project, pub said: String, pub items: Vec<String>, pub moved: TimeMap }
pub enum Strength { Light, Medium, Strong }
pub enum Curve { FastIn, FastOut, SlowMiddle, FastMiddle, Pulse } // speed(strength, u) also draws an icon
pub fn clip_at(project: &Project, at: f64) -> Result<&str>;
pub fn freeze(job: &mut Job, project: &Project, item: &str, at: f64, length: f64) -> Result<Made>;
pub fn reverse(job: &mut Job, project: &Project, item: &str, sound: bool) -> Result<Made>;       // again: forwards
pub fn ramp(job: &mut Job, project: &Project, item: &str, curve: Option<Curve>, strength: Strength, mute: bool) -> Result<Made>;
pub fn steady(job: &mut Job, project: &Project, item: &str, strength: Option<Strength>) -> Result<Made>;
pub fn sound(job: &mut Job, project: &Project, item: &str) -> Result<Made>;
pub fn follow(job: &mut Job, project: &Project, item: &str) -> Result<Made>;
pub fn subject(job: &mut Job, project: &Project, item: &str) -> Result<Subject>;                 // focus points only
pub fn beats(ws: &Workspace, file: &Path) -> Result<Beats>;
pub fn on_timeline(project: &Project, asset: &str, beats: &Beats) -> Vec<f64>;
pub fn snap(project: &Project, dir: &Path, beats: &[f64], range: (f64, f64)) -> Result<(Made, Snapped)>;
pub fn mark_beats(project: &Project, beats: &[f64], range: (f64, f64)) -> Result<Made>;
pub fn made_from(project: &Project, project_dir: &Path, asset: &str) -> Option<MadeFrom>;
pub fn changes(base: &Project, next: &Project) -> Vec<Op>;
```

- **Nothing is saved.** A tool returns the changed project. The caller applies `changes(&base,
  &made.project)` as one undo step, as `veecut clip` does inside `edit_project`. Tools block, up to
  minutes for long clips, so call them from a worker thread. When one fails or `Stop` ends it, the
  project and the folder are as they were.
- **Files.** `media/<recording>-<tool>-<key>.png|mov|wav` in the project's folder, written beside a
  temporary name and renamed when done. The key stands for the source file (name, size, date), the
  part used and the settings, so the same request finds the same file. `<file>.made.json` says what
  it was made from (`made_from`). The project needs these files: `copy_project` copies them, and a
  hand-off to another editor finds ordinary media. Originals are only read. Video is H.264 at the
  source's size and rate (ramps at the project's) with keyframes twice a second, ProRes 4444 when it
  has transparency; HDR becomes SDR. Files go on for a second past both ends of the clip where the
  source does, so it can be lengthened and its cuts can move. Frames stream through, so a long clip
  takes no more memory than a short one.
- **A tool used again starts from the recording**, not from its own result: another ramp or strength
  replaces the last one, a second reverse plays forwards, and `None` takes a ramp or steadying off.
  Transcript words, face boxes and rights go to the new asset with it.
- **The rest of the timeline** follows the main track (`around.rs`). `TimeMap` says where moments
  went. Captions stay on their words, titles last as long as what they stood over, cutaways, sounds
  and marks keep their moment, and music plays on.
- **Freeze** cuts right after the frame at the playhead, or on the clip's edge at its first and last
  frame, and puts a still there. ffmpeg draws the still with the renderer's own crop and size, so it
  is the same picture to the pixel, with the crop, zoom, look, place and cut-out of that moment.
  Cutaways over the cut freeze too, and a voice on its own track finishes its word and waits. A word
  that begins on that frame is said after the pause.
- **Ramps** blend frames where they run fast, as a shutter would, and keep the clip's first and last
  frame whole. The sound keeps its pitch and has no seams (WSOLA). A clip under a voice on its own
  track keeps its length, so nothing slides away from what is said, and only the captions of its own
  words follow the ramp; otherwise its length changes and the rest moves along.
- **Reverse** takes the captions of the clip off, since nobody can read along, and writes them again
  when it plays forwards.
- **Steady** follows points all over a small grey copy (Lucas and Kanade) and takes the shift, turn
  and scale most of them agree on (RANSAC), so somebody walking through the shot does not count. The
  path is smoothed over 0.25, 0.7 or 2 seconds, the picture gets at most 6, 12 or 25% closer, and only
  as much as the worst frame needs. It handles cuts inside a clip. The shake is measured before and on
  the finished file; a shot that is steady already, or that has too little to hold on to, is refused.
- **Follow** aims the crop at the face (`project.faces`, else `face_track`), or without one at what
  moves apart from the camera and what stands out by its colour. What is smaller than a twentieth of
  the picture, such as a lamp, counts no more than what comes next, something wider than the crop is
  shown from its middle, and a place at the side has to show clearly more than the middle does. When
  that stays in place it only sets the clip's focus. When it moves, it makes a cropped file whose window glides along. That file has
  one shape: whoever changes `canvas` calls `let_go`, which gives those clips their whole picture
  back and names them. A frozen picture beside such a clip gets the same framing (`stills`).
- **Beats** come from `analyze::beats` and are kept in `.veecut/beats/`. `snap` rolls main-track cuts,
  so one clip gives what its neighbour takes and nothing else moves. It leaves cuts that would go
  through a spoken word, run out of footage or break a freeze. Words come from the transcripts, and
  from the captions only when there are none. A cut is where the next clip
  starts, also when the two crossfade. It stays when a picture over the video begins or ends with it.

### `captions`

```rust
/// Caption pages for every playback of a kept transcript word. Search and captions share the
/// same midpoint rule, speed mapping and clip bounds. A replay starts a fresh page. Cuts,
/// pauses and punctuation guide the phrase boundaries; names and quantities stay together,
/// and pages hold for 0.6 s where the available timeline permits. Rendering omits trailing
/// commas and periods in uppercase. No page goes on after the picture (`Project::picture_end`).
pub fn build(project: &Project, transcript: &Transcript) -> Vec<Item>;
/// `build` for every recording, merged in timeline order with new IDs and no overlaps.
pub fn build_all(project: &Project, transcripts: &[Transcript]) -> Vec<Item>;
/// Plan a single undoable batch from the reviewed `build` result, avoiding ID collisions.
pub fn replacement_ops(project: &Project, items: Vec<Item>) -> Result<Vec<Op>>;
/// Replaces the items on the first captions track with `build`, all in one size (`settle`).
pub fn apply(project: &mut Project, transcript: &Transcript) -> Result<usize>;
/// The pages on the first captions track. In a music video `lyrics` (crate) makes them from the lines
/// of the song: a line stays whole unless it has more than three rows, then its pages share its time.
/// Without a lyrics file `sung` finds the lines: a held last word, a capital letter, a comma. New pages
/// for another size or shape break only inside the pages there are.
pub fn current(project: &Project) -> &[Item];
/// Lines rebuilt pages up with the current ones by start time. A row is Same, Added, Removed,
/// Retimed (other end) or Words (same edges: "Wording", "Word timing" or "Emphasis").
/// Ripple rounding below 1e-7 s is not a change. Studio's review, CLI and MCP share it.
pub fn compare(current: &[Item], pages: &[Item]) -> Vec<PageRow>;
/// Copies the current words onto the rebuilt page of each Words row; the rebuilt ID stays.
pub fn keep_words(current: &[Item], pages: &mut [Item], rows: impl IntoIterator<Item = PageRow>) -> usize;
pub fn to_srt(project: &Project) -> String;
pub fn to_vtt(project: &Project) -> String; // `&` and `<` escaped, as WebVTT asks
```

`subtitles` is the way back. `import` reads SubRip and WebVTT, any line ending and Windows' older
text encodings (`decode`), and keeps the lines of the file as pages. A cue at the time of a page with
as many words keeps the times of its words and what is marked, so a file VeeCut wrote changes nothing.
In other cues each word gets time by its length. `second_line` puts another language on a text track
named "Second language", smaller and right under the box of each caption. Captions near the bottom go
up for it, and it goes over them only where a face leaves no other room; done again it replaces that
track.

### `actions`

One list of everything simple VeeCut can do to an edit, for Studio, `veecut do` and MCP.

```rust
pub fn all() -> &'static [Action];              // id, name, icon, group, words, inputs, kinds
pub fn find(id: &str) -> Option<&'static Action>;
pub struct Scene<'a> { ws, project, file, at, selection }   // the edit and where the person is in it
pub fn measure(scene: &Scene, stop: &Stop) -> Result<()>;   // decodes; loudness kept in the project's .cache/
pub fn suggest(scene: &Scene, limit: usize) -> Vec<Suggestion>;      // pure; saved words and loudness only
pub fn understand(text: &str, scene: &Scene) -> Vec<Match>;          // empty = not fully understood
pub fn understand_with(text: &str, given: &Inputs, scene: &Scene) -> Result<Vec<Match>>; // and inputs beside it
pub fn closest(text: &str, scene: &Scene, limit: usize) -> Closest;  // why not, what to say, where in the app
pub fn places(steps: &[Match], scene: &Scene) -> Vec<(f64, Vec<Match>)>;  // words said more than once: the request for each
pub fn title_line(scene: &Scene) -> Option<String>;         // what a title without words says
pub fn download_first(steps: &[Match], scene: &Scene) -> Vec<Download>;   // speech, cut-out or voice model
pub fn agree(steps: &mut [Match]);                          // the person said yes to that download
pub fn run(id: &str, inputs: &Inputs, scene: &Scene, progress, stop: &Stop) -> Result<Done>;
pub fn run_all(steps: &[Match], scene: &Scene, progress, stop: &Stop) -> Result<Done>;
// For an editor that works on the words themselves (`spoken.rs`):
pub fn spoken(scene: &Scene) -> Option<Spoken>;             // words() on the timeline, pauses, search()
pub fn cut(project: &Project, parts: Vec<(f64, f64)>) -> Result<Project>;
pub fn caption_looks() -> Vec<(&'static str, CaptionStyle)>;
pub fn restyle_captions(project: &Project, look: &CaptionStyle) -> Result<Project>;
```

- `run` works on a copy, only through `ops`, and never writes `project.json`: the caller saves
  `Done::project` as one undo step with `save_project_if`. An edit that is already so returns the
  error `NothingToDo`. `check_video` returns the project unchanged.
- After `run_all`, `Done::parts` names what each step did, the one a viewer notices most first, and
  `Done::skipped` the steps whose result was there already. `Done::warnings` is only what to look at.
- `start_over` goes back to the first saved version with the recipe's notes. When the versions before
  it are gone, or the edit is a copy, the recipe runs again. Its transcripts travel in
  `Done::transcripts`, where later steps of the same request read them, and `Done::keep_words` writes
  them once the project is saved. A recording that is heard differently this time gets a new asset id,
  so the words of the edit before stay beside the new ones and Undo finds them
  (`recipes::heard`, not `transcript.json`, says which are whose). A dry run, a failed save or Stop
  leaves a person's corrected words alone. An edit that no recipe made has no first draft.
- `download_first` names every model a request needs and does not have yet, with its size: the speech
  model, the cut-out model, a voice. Studio asks once for all of them, and `veecut do --dry-run`
  stops with the size unless `--download` is there. `agree` writes the yes into the steps.
- `added.rs` changes or takes off what is in the edit already: `remove`, `change_text` and `move`.
  They mean the thing that is selected, then the one at the playhead, then the only one there is. When
  several could be meant they name them and change nothing. `name` says which: a sticker by its name, a
  text by its words. `parts.rs` cuts out or keeps a part by
  its times.
- `add_music` lays a file, the first of `my-sounds/music/` or one of the five `sfx::Bed`s, the same way as the Audio
  tab, and names the music that made room for it. `punch_ins` replaces only zooms VeeCut made itself.
- `switch_camera` (`actions/cameras.rs`) puts another camera of the talk under the same words: the
  other one, one by its number, whoever speaks, or each in turn. It uses `Project.cameras`, and lines
  the recordings up by their sound in an edit from before those were kept. The time comes from the
  voice track, so a clip that slipped is in step again. Crop, mask and zoom aims belong to a camera
  and do not go along. A stabilized clip counts as the camera it was made from. Without a time it
  works like a live switch, from the playhead to the next change. With one recording, "whoever speaks" aims
  the crop (`recipes::follow`).
- `name_tag` without a time looks for the person (`cameras::introduce`): the camera with the name in
  its file's name, else the first who speaks, else somebody no tag stands under yet. When it cannot
  tell it asks for a time.
- What a request leaves alone: `keep_clear` and `reframe` take the moments it is about. A new shape
  keeps bars, zooms made by hand and crops aimed by hand (`recipes::aimed_by_hand`).
- A split screen is an overlay on one of the four `ops::Side` halves, with the main clips under it
  shifted. `Op::Delete` of that half moves them back; `change_shape` turns the halves with the video.
- Footage laid over the video begins past its slate and black (`recipes::shows_from`).
- Inputs are text (`BTreeMap<String, String>`) checked against the action's `InputKind` first.
- Cuts are planned on the words as they are on the timeline (`said.rs`), so they hold after changes
  by hand. `timemap.rs` applies them: picture and voice are cut or retimed together; captions keep
  every word on its sound, titles are not split, music plays on.
- Quiet is a pause only while a recording with words is on and nothing else is heard. Sound of a
  second or more without words stays (`CutSettings::keep_sounds`; the recipes leave it out, since a
  raw take is used for its talk). Where nobody has listened yet, nothing counts as quiet.
- `cut_pauses pace=calm` cuts only long pauses (about 1.5 seconds or more). `bring_back_pauses`
  restores shorter gaps between normal-speed clips of the same recording, only when the original
  sound is quiet and no word was cut. Pulling the clip edges out moves the other tracks with them.
- `actions/tests/times.rs` runs random cuts, speeds, freezes and crossfades on random edits and
  checks that every kept word is heard once with its caption on it, that music has no hole, that
  notes stay on their word and that one undo goes back. Run it with `VEECUT_TIMES=2000` after a
  change to anything that moves time.
- `make_shorter` (`actions/shorter.rs`) never makes more than the length asked for. From a talk it
  picks stretches of whole sentences by `analyze::strengths` (`choose`): the line that says what the
  video is about and the one its title quotes stay, a line that leans on the one before it never comes
  without that one, and a question or an announcement ("they fall into two categories") never without
  what is said next. Each cut costs something: most in the middle of a thought, more the further it
  jumps, and so much into an answer whose question went that it does not happen. Ending in the middle
  of an answer costs nearly as much, and so does leaving out one of a counted list ("Second, …",
  "Pangalawa, …") when a later one stays. A jump costs most in a lesson, so in short it still goes from its
  first step to its result (`Costs::of`). Calls ("how do you hear me?") are worth nothing. Answers
  given twice are in it once. A video that plays to music and in which nobody talks keeps its
  beginning and ends after a sung line or on a cut, with the song. Lines of text that tell the whole
  video share the new length in order.
- `fill_frame` gives back the space a first cut left below a screen for captions, so the recording is
  as large as without them. One that is shown whole with bars beside it stays, because filling the
  canvas would crop its edges.
- `change_shape` without `fill` shows a recording of a screen whole, with soft sides and the captions
  below it, and aims other footage at what there is to see. Large words behind a head for which there
  is no room in the new shape go with their cut-out, and a warning says so.
- Texts are placed by `graphics::clear_text`, as `add_text` does, and pictures by `place.rs`, with the
  same boxes the renderer draws (`Graphics::text_box`, `graphics::faces_between`).
- `understand` reads each word into a meaning or a value (time, file, place, colour, quoted or
  spoken text) and needs a use for all of them. One word without a use and the request goes to an
  agent, so it does too little rather than the wrong thing. `actions/tests/*.txt` hold the requests
  it is measured on.
- Words that go on the picture stay as they were typed, with their signs and capitals. "At the start",
  "at the end" and a time behind them are the place, unless the words are in quotes.
- `limits.rs` takes out the parts that only protect the rest ("but keep it quiet", "don't cover her
  face"), when the action keeps to them anyway. Anything else that limits a request refuses it.
- "2 seconds at 0:20" is one part, 0:20 to 0:22, whatever the action. "And" joins two times only behind
  "between".
- `near.rs` answers a refusal. `wrong` looks for what no other words can mend: a file, a clip, a line or
  a time that is not there, a part the wrong way round. `GAPS` says why, for wishes that come up often,
  and `Closest::open` where the app has it. `Closest::say` holds
  words that work in this edit, read by `understand` before they are offered, and `actions` the
  nearest ones; one that does the opposite is left out, and so
  is every action that takes something out or changes the whole video (`WIDE`). `like` is an example with a name of ours in
  it, for a terminal and MCP: a button for it would put that name in somebody's video. `command` is
  what does it outside of the actions, such as `veecut undo`.
- `mood` then looks at the small words: a question ("do we need music?") and a remark ("the music is
  ok now", "gusto ko yung music", "tinanggal ko na") run nothing. What is wrong with an edit ("the
  music is too loud") does ask for its repair.
- "This clip" (`Slot::This`) is the selected clip, or the one at the playhead: `clips=this`, its part
  of the video or its start, whichever the action takes. An action that only knows the whole video is
  refused (`Reader::on_this`).
- `understand_with` gives each input to the one step that takes it. It wins over the words, and stands
  in for what they leave out: "slow down" with `from` and `to` is a whole request.
- `suggest` must stay under 10 ms on a ten-minute edit. Call `measure` first, off the UI thread.
  With something selected it says only what can be done to that, and nothing about the rest of the
  video. `chosen.rs` has the three actions for it: `resize`, `keep_moving` and `effect_strength` work
  on the selected title, sticker, picture or effect, or on the topmost one at the playhead.
- An action that can be about one clip has an input `clips`, `all` or `this`. Left out, it means the
  selected clips, and the whole video when nothing is selected; `Edit::chosen` in `clips.rs` is the
  one place that decides it. With `from` and `to` the clip is split there first (`Edit::isolate`).
- Freeze, reverse, ramp, steady, follow, a clip's own sound and the beat are [`derive`](#derive-the-clip-tools); an
  action only picks the clips. Over several clips the ones with nothing to do are skipped.
- `volume of=everything` moves the loudness the mix is brought to, since a gain on every clip would
  be undone by that.
- `add_voice_over` in a video without a camera makes it longer: the voice is the video there.
  `recipes::go_on` takes the background, the music and the end card along.
- `change_voice` and `say_instead` (`reading.rs`) read the script again. `timemap::reshape` moves
  captions, pictures and titles from the beginning of each old word to that of the new one. A voice that
  costs money is only taken by its name. A script of 22 s took 14 s, one changed sentence 5 s. The
  transcript of the old reading stays as it is, and the script that is read again is the one in the
  captions (`as_written`), so undo brings back the words with the voice.
- `end_card` on a video without a camera whose captions have no room beside the card comes after the last
  word, and `go_on` makes the video that much longer.
- `voice_over` returns `speak::NeedsDownload` unless its input `download` is `yes`. Ask the person,
  then run it again with that. `veecut do --download` and `download: true` over MCP set it.
- `save_sound` writes a file to `outbox/` and leaves the project alone.
- In `understand`, `asks.rs` holds the rules of these actions, one arm each. A sentence that
  is not understood is read again without its reason ("so I can post it", "para", "kasi"), then
  without the parts that only tell about the video ("my room is noisy"): `Reader::asked`.
- `actions/tests/requests.txt` must be read exactly, and `picked.txt` with a clip selected.
  `others.txt` and `newer.txt` were written by language models that did not see the words; only the
  share that is right counts there.

A new action is one entry in `list.rs`, one arm in `run`, its words in `words.rs` with a rule in
`asks.rs`, and requests in `actions/tests/requests.txt`.

### `fix`

```rust
pub enum Fix { Pictures, Music, Lyrics, SwapFound, SearchFailed { why }, BigWord { at, seconds, word }, .. }
pub struct Stuck { pub says: String, pub fix: Fix }   // an error in words for a person, with the way out
```

What VeeCut writes for a person (notes to check, summaries, errors) names no command, flag or web
address, because Studio shows the same sentence. The way out goes beside it: `Stuck` for an error,
`EditReport::fixes` for a line in `review`. `veecut/src/fix_cmd.rs` turns it into the command, for
the terminal and MCP. A time is written "at 0:14", which Studio turns into a button; "at 0:14 of the
recording" is a time in the file and is left alone.

### `stickers`

```rust
pub fn all() -> impl Iterator<Item = &'static Sticker>;          // name, group, words; by Group
pub fn search(words: &str) -> Vec<&'static Sticker>;             // English and Tagalog, half typed, closest first
pub fn find(words: &str) -> Option<&'static Sticker>;            // whole words only, for requests
pub struct Put<'a> { at, seconds, center: Option<Point>, repeat: LoopAnim, track: Option<&'a str> }
pub fn add(project: &mut Project, dir: &Path, sticker: &Sticker, put: &Put) -> Result<String>;   // the item's id
pub fn add_file(project: &mut Project, dir: &Path, file: &Path, put: &Put) -> Result<String>;    // a picture
pub fn set_repeat(item: &Item, repeat: LoopAnim) -> Op;
```

- A picture sticker (`list.rs`) becomes an ordinary overlay clip. Its WebP is copied into the project's
  `stickers/` folder once, so a project opens and renders without this module. The drawn ones
  (`drawn.rs`) are one shape or one text each, so their words and colours stay editable.
- Without a `center` it takes the first place in the safe area that is clear of the faces
  (`graphics::clear_frame`), of overlays and titles at that time and of the captions. Without room it
  gets smaller, and in the end covers as little as it can, a face least of all.
- To add one: a line in `list.rs` with its Fluent file name, name, group and words, the closest first,
  then `python3 scripts/stickers.py`, which fetches the picture at the pinned commit.

### `handoff`

```rust
pub struct Handoff { pub fcpxml: String, pub left_out: Vec<String> }
pub fn fcpxml(project: &Project, project_dir: &Path) -> Result<Handoff>;
pub struct Saved { pub fcpxml: PathBuf, pub srt: Option<PathBuf>, pub left_out: Vec<String> }
pub fn save(project: &Project, project_dir: &Path, out: &Path) -> Result<Saved>; // captions beside it as .srt
```

FCPXML 1.10 for Final Cut Pro and DaVinci Resolve. The main track is the storyline; overlay
tracks are lanes 1 and up, audio tracks lanes -1 and down, and a gap carries what plays past the
last clip. Times are fractions: timeline times on the canvas frame grid, source times on the
asset's, whose rate is the nearest one editors know. A connected clip's offset is on its host's
clock, which starts at the host's `start`. Speed becomes a linear `timeMap`; `Fit::Cover` with a
focus becomes `fill` plus the shift that keeps the subject in frame; volume becomes dB. A missing
media file is an error. An overlay clip goes over silent unless it is `heard`, as in the render.
Titles, zooms, transitions, colour, effects, crops, cut-outs, animations, backdrops, voice changes,
fades and ducking do not travel: `left_out` counts them for the person. Checked against Apple's 1.10 DTD, with
OpenTimelineIO's reader and by placing every clip with the DTD's own rules, all within one frame.
Not yet opened in either editor.

### `generate` (Higgsfield)

`Higgsfield::find` resolves `VEECUT_HIGGSFIELD`, or `higgsfield` with the same lookup as the agents,
which also searches the usual install folders that an app opened from Finder has no PATH for. It
runs the npm package's native `vendor/hf` (`hf.exe`) instead of Node or a `.cmd` shim and sets
`HIGGSFIELD_INSTALL_METHOD=npm`. A shim without its native executable is refused.
Every call uses an argv, never a shell. VeeCut never reads, stores or prints the Higgsfield token.
The official CLI owns browser sign-in and its credentials. VeeCut inherits the child environment
but removes names ending in `_API_KEY`, `_TOKEN`, `_SECRET` or `_PASSWORD`, except `HIGGSFIELD_*`.

```rust
pub enum Media { Video, Image, Song, Sound, Voice } // Higgsfield calls the last three "audio"; the model's name tells them apart
pub enum Readiness { Ready { plan: String, credits: f64 }, NotInstalled, SignedOut, NoWorkspace, CheckFailed(String) }
pub struct Model { pub id: String, pub name: String }
pub struct Param { pub name: String, pub kind: String, pub default: serde_json::Value, pub required: bool, pub choices: Vec<serde_json::Value> }
pub struct Job { pub model: String, pub prompt: String, pub start_image: Option<PathBuf>, pub params: BTreeMap<String, String>, pub project: Option<String> }
pub struct Limits { pub per_job: f64, pub per_day: f64 }
pub struct Generated { pub path: PathBuf, pub job_id: String, pub credits: f64, pub media: Media }
pub enum Outcome { Done(Generated), Running { job_id: String } }
pub struct Stop; // Clone + Default; stop() cancels local waiting, is_stopped() reads the flag
impl Higgsfield {
    pub fn find() -> Option<Self>;
    pub fn status(&self) -> Readiness; // up to 40 seconds, so never on the UI thread; only plan and credits leave the account response
    pub fn login(&self) -> std::process::Command; // caller chooses terminal or piped stdio
    pub fn logout(&self) -> Result<()>;
    pub fn workspaces(&self) -> Result<Vec<(String, String)>>;
    pub fn set_workspace(&self, id: &str) -> Result<()>;
    pub fn models(&self, media: Media) -> Result<Vec<Model>>;
    pub fn listed_with(&self, media: Media) -> Result<Vec<(Media, Model)>>; // the whole list `media` is in
    pub fn media_of(&self, model: &str) -> Result<Option<Media>>;
    pub fn voices(&self) -> Result<Vec<TheirVoice>>; // id, name, voice_type
    pub fn params(&self, model: &str) -> Result<Vec<Param>>;
    pub fn quote(&self, job: &Job) -> Result<f64>;
}
pub fn prepare_job(hf: &Higgsfield, media: Media, model: Option<&str>, prompt: &str,
                   start_image: Option<PathBuf>, params: BTreeMap<String, String>, canvas: Option<&Canvas>) -> Result<Job>;
pub fn generate(ws: &Workspace, hf: &Higgsfield, job: &Job, accepted: f64, limits: &Limits,
                wait: Duration, stop: &Stop, progress: &mut dyn FnMut(&str)) -> Result<Outcome>;
pub fn resume(ws: &Workspace, hf: &Higgsfield, job_id: &str, wait: Duration,
              stop: &Stop, progress: &mut dyn FnMut(&str)) -> Result<Outcome>;
pub fn jobs(ws: &Workspace) -> Result<Vec<JobRecord>>; // newest first; pending and finished
pub fn spent_today(home: &Path) -> f64;
pub fn confined_image(ws: &Workspace, path: &Path) -> Result<PathBuf>;
pub fn snapshot_image(ws: &Workspace, path: &Path) -> Result<ConfinedUpload>; // owns a temporary copy; path() is CLI input
pub fn validate_placement(job: &Job, media: Media, at: f64) -> Result<()>;
pub struct RecoveryConfirmation<'a> { pub creation_id: &'a str, pub choice: &'a str }
pub struct RecoveryReview { pub creation_id: String, pub candidates: Vec<RecoveryCandidate>, pub list_error: Option<String> }
pub fn recovery_candidates(hf: &Higgsfield) -> Result<Option<RecoveryReview>>;
pub fn reconcile(hf: &Higgsfield, confirmation: Option<RecoveryConfirmation<'_>>) -> Result<Vec<String>>; // None is automatic
pub fn import(ws: &Workspace, project: &mut Project, project_dir: &Path,
              generated: &Generated, at: Option<f64>) -> Result<String>; // None imports only; Some places B-roll
pub fn song_seconds(project: &Project) -> f64; // as long as the edit, within what the model makes
pub struct PictureLine<'a> { pub text: &'a str, pub start: f64, pub end: f64 }
pub struct PictureQuote { pub count: usize, pub credits: f64, pub balance: f64, pub remaining_today: f64 }
pub struct Picture { pub path: PathBuf, pub asset: String }
pub struct Pictures { pub files: Vec<Option<Picture>>, pub review: Vec<String>, pub fixes: Vec<(String, Fix)> }
pub fn pictures_for_lines(ws: &Workspace, hf: &Higgsfield, lines: &[PictureLine<'_>], style: &str,
                         project: &mut Project, project_dir: &Path, limits: &Limits,
                         approve: &mut dyn FnMut(&PictureQuote) -> Result<f64>,
                         progress: &mut dyn FnMut(&str)) -> Result<Pictures>;
pub fn picture_estimate(hf: &Higgsfield, canvas: &Canvas) -> Result<f64>;
```

`prepare_job` checks the current model list and parameter schema. Pictures default to
`gpt_image_2_6`; videos to `seedance_2_5`, draft, 5 seconds, 720p. A start image selects
`omni_reference` for Seedance. Songs default to `elevenlabs_music_v2_5` with `force_instrumental`
unless there are lyrics, sounds to `mirelo_text_to_sfx_2`, 3 seconds. `import` gives a song the music
role and lays it as `recipes::set_music` does, and a sound its own clip at the time. The nearest supported aspect ratio follows the project canvas
(4:5 becomes 3:4 when that model has no 4:5). Missing defaults name the current models instead
of silently switching. Additional parameters are scalar schema fields; file/reference fields
and `@file` values are refused. Start media uses the separate typed path.

Start images are uploaded to Higgsfield, including during a price check. CLI and Studio accept
files the person chooses. MCP canonicalizes the path inside its workspace, opens the file,
checks the opened handle's actual location and media signature, then snapshots that handle to
a private temporary file held for the whole request. Swapping the original to a symlink during
model lookups cannot redirect the upload. A document or a symlink outside is refused.

Every creation obtains a fresh quote. The accepted price must match within 0.01 credits.
`[higgsfield] max_credits_per_job = 40` and `max_credits_per_day = 200` are the defaults;
`Config::higgsfield_limits()` supplies them. Until `connected` is true, no Higgsfield MCP tool and
no `veecut generate` in an agent run starts its CLI, not even for a price; `doctor` and `connect`
do not either. `veecut connect higgsfield` or Studio's Connections window sets it, `disconnect`
clears it. `agents_may_spend` (default false) is separate: MCP
`generate`, and `veecut generate` and `edit --generate-pictures` in an agent run, refuse without it
before anything is quoted or uploaded, because an agent can fetch and repeat a price itself.
A home-level file lock serializes quote/check/create and the append-only spend ledger, preventing
two workspaces from spending the same allowance. Malformed ledgers fail closed. Each job is saved
atomically in the workspace before waiting.
`JobRecord` keeps `job_id`, `model`, `display_name`, `media`, `prompt`, `params`, `credits`,
`created_at`, `project`, `status` and optional downloaded `path`. Cancel and timeout leave server
jobs running; `resume` never creates a replacement or charges again.
A write-ahead `higgsfield-create.json` in VeeCut's home covers a crash before those writes.
The next creation or `generate jobs` reconciles it against the free job list: model, prompt,
creation time and saved scalar inputs must match exactly one job. A start image cannot be
matched from local paths, so it needs a human choice unless returned IDs were already saved.
Known returned IDs are recovered directly. Existing ledger entries are not charged twice.
A recovered job is resumed or reported before any new creation, including a retried request
whose private upload snapshot has a different path.
When the list reaches back past the attempt, the attempt is two minutes old and no job for the same model and
prompt is near it, nothing was made and the record goes by itself (`made_nothing`); an hour of slack covers two
clocks that differ. An ambiguous or unavailable list keeps spending blocked;
`veecut generate jobs --reconcile` lists candidates and asks the person in a terminal to choose.
The person can also enter a job ID checked in Higgsfield when the recent list is incomplete or
unavailable. A free `generate get` must verify that ID, model and prompt before it is recorded.
Selecting `none` confirms by hand that no job was created.
Each creation has a stored fingerprint, shown with the recovery candidates. Confirmation carries
that identity back to the engine, which compares it under the spend lock before changing the
record or ledger. If another session resolved or replaced the creation, the stale answer is
refused and asks for a fresh prompt. Older pending records receive an identity when reviewed.
Waiting, lock acquisition and downloading share the caller's deadline and cancellation flag.
Cancel leaves the job resumable; it never cancels or refunds the job on Higgsfield.

Found and generated downloads reject a symlinked `footage/` directory or one resolving outside
the workspace. They unlink an existing `.part` entry without touching its target, create the
replacement exclusively, and publish media and sidecars by rename. The shared atomic writer
replaces planted sidecar links instead of following them. These path checks cover planted links;
a writer actively swapping parent directories remains a documented directory-handle limitation.

Results reuse footage's `.part` download, size caps, file-signature sniff and ffprobe check.
Only HTTPS is accepted, including redirects. VeeCut names files `footage/higgsfield-<job-id>.<ext>`
from the sniffed type. Adjacent source sidecars record provider `higgsfield`, display model,
prompt, job ID, date and "Made with Higgsfield under your plan". Source titles and credits say
AI-generated. These sources are not flagged by the rights gate. Surfaces import through the
shared asset reader and validated ops; generation itself does not edit or save a project.
CLI errors expose only the first error line and hint, with private details removed, never raw
account output. An error line that means the request never left the computer (no response,
DNS, refused or reset connections) becomes "Could not reach Higgsfield: … Check your internet
connection, then check again. If other websites open, try another network." CLI unlimited plans
still spend credits on generated media.

Some routes lose part of the new connections, and the CLI waits 30 seconds on a lost one. So
`Higgsfield::ask` sends a free request (account, workspaces, models, a price, job lookups) again
when it has been silent for four seconds, up to six times beside each other, and takes the first
answer. The time limit is the same as for one try. An answer such as "signed out" ends it at once;
"Higgsfield API request failed", which says nothing, is asked for twice more. What a model takes is
asked once in ten minutes, and what a voice-over costs once in two; a job is priced afresh under the lock
before it is made.
No try is cut short, because the CLI may be renewing its sign-in. Creating a job, a price with a
start image (which uploads it) and account changes go out once.

Typed requests never spend. `actions::paid(words, scene)` reads "make a song about my cat", "gawa ka ng tunog
ng aso" and "use a Higgsfield voice", after `understand` found nothing free for them, and a voice-over in a
voice that costs credits. Studio opens the form with the words in it; `do` answers with the command, or over MCP
with the tool.

`pictures_for_lines` quotes one default-model image for each ordered timed line. Its prompt
joins the style, the topic (the recipe's opening line or the track name, as "A scene about
…" for every later line, so a phrase keeps its subject), the line, and "one single image, not a
collage or panels, no text, no letters, no logos". Before creating jobs it checks
each price, the total against the rolling daily allowance and balance, then asks the caller
to accept that exact total. At most three jobs run at once. Imports use the same validated
ops and provenance as single generation. Result slots stay in line order, including `None`
for failed or still-running lines; review names the line, time and resumable job when known.
`picture_estimate` supplies a free single-picture quote for Studio's pre-transcription estimate.
`picture_sentences` preserves transcript sentence boundaries and subdivides a sentence longer
than six seconds or sixteen words at its longest inter-word pause, repeating until each phrase
fits (a single word cannot be split). Gaps of at least 0.3 seconds are preferred; shorter gaps
still divide continuous speech. Word indices and timestamps map through source cuts, so missing
punctuation cannot force a whole narration into one picture. Explainer, Documentary and
transcribed MusicVideo use this split only when generating.


### `workspace`, `style`, `config`, `agent`

```rust
pub struct Workspace { pub root: PathBuf }
impl Workspace {
    pub fn init(root: &Path) -> Result<Workspace>;      // idempotent; refreshes built-ins in both skill roots
    pub fn open(start: &Path) -> Result<Workspace>;     // walks up to the folder holding .veecut/
    pub fn inbox(&self) -> PathBuf; pub fn outbox(&self) -> PathBuf; pub fn projects(&self) -> PathBuf;
    pub fn create_project(&self, name: &str, kind: VideoKind, canvas: Canvas) -> Result<(PathBuf, Project)>;
    // The folder of a recipe is no project until it saves one. It holds the lock of `.begun` meanwhile;
    // take_back removes folders whose program was killed, before the next recipe and after a stopped run.
    pub fn begin_project(&self, name: &str, kind: VideoKind, canvas: Canvas) -> Result<(Begun, Project)>;
    pub fn take_back(&self) -> bool;
    // None: the project of the agent run around this program (`agent::run_project`), else the one saved last.
    // A name that fits none is answered with the projects that do, or with the newest ten.
    pub fn resolve_project(&self, selector: Option<&str>) -> Result<PathBuf>;
    pub fn undos_to(&self, project_dir: &Path, before: &[u8]) -> Result<Option<usize>>; // undos back to that project.json
    // A new folder in projects/ named `name` (default "<name> copy") with the project file and its
    // other files, hidden media folders included; .history, .cache, .veecut, the lock and preview
    // work files stay behind. Asset paths that leave the project folder are rewritten; a project
    // this build may not save is copied byte for byte. A folder that holds projects/ is refused.
    pub fn copy_project(&self, dir: &Path, name: &str) -> Result<PathBuf>;
    // Omit just style_parts in a new copy for v1–3 readers. Refuse unknown fields
    // and features before creating a destination; the original is never rewritten.
    pub fn copy_project_for_v3(&self, dir: &Path, name: &str) -> Result<PathBuf>;
    pub fn add_asset(&self, project: &mut Project, project_dir: &Path, file: &Path, role: AssetRole) -> Result<String>;
    // workspace/relink.rs: relink::missing(project, dir) lists assets whose file is gone.
    // find_missing searches folders by the recorded file name (split on `/` and `\`, so a
    // Windows-saved path works on macOS; case-insensitive on Windows and macOS; depth 6, hidden
    // folders and node_modules skipped, 50,000 entries at most), dedupes matches by canonical
    // path, and probes each: exactly one usable file is `found`, otherwise `problem` says none,
    // several or why the match does not fit.
    pub fn find_missing(&self, project: &Project, project_dir: &Path, folders: &[PathBuf]) -> Vec<Relink>;
    // Op::Set of /assets/N with the new path (stored like add_asset) and refreshed probe fields;
    // the id, role and project.sources provenance stay. Refuses another kind or a file more
    // than 0.5 s shorter than the asset.
    pub fn relink_op(&self, project: &Project, project_dir: &Path, id: &str, file: &Path) -> Result<Op>;
    pub fn load_project(&self, project_dir: &Path) -> Result<Loaded>;   // Loaded { project, access, revision: [u8; 32] }
    pub fn save_project(&self, project_dir: &Path, project: &Project) -> Result<()>; // save_project_if(.., None)
    pub fn save_project_if(&self, project_dir: &Path, project: &Project, base: Option<&[u8; 32]>) -> Result<[u8; 32]>;
    pub fn edit_project<T>(&self, project_dir: &Path, f: impl FnOnce(&mut Project) -> Result<T>) -> Result<T>;
    pub fn undo(&self, project_dir: &Path) -> Result<Project>;          // redo likewise
    pub fn list_projects(&self) -> Result<Vec<(String, PathBuf)>>;
    pub fn newest_inbox_video(&self) -> Option<PathBuf>;
    pub fn next_draft_path(&self, slug: &str) -> Result<PathBuf>;   // outbox/<slug>-v<n>.mp4
    // Draft(u64), Final, or Named(u64): one note_export noted, since "My trip 2.mp4" names no project.
    pub fn project_exports(&self, slug: &str) -> Result<Vec<(ExportName, PathBuf)>>;
    pub fn note_export(&self, dir: &Path, video: &Path) -> Result<()>; // in <project>/.veecut/exports.json, not copied
    pub fn check_output(&self, path: &Path) -> Result<()>;  // refuses output onto the workspace's own files
    pub fn check_words(&self, path: &Path) -> Result<()>;   // whether a script, lines or lyrics may come from there
}
pub fn read_words(path: &Path) -> Result<String>; // the words of a text file, after the same check
// workspace::harness
pub fn check(ws: &Workspace) -> Vec<Wiring>;   // each maintained agent file: present, current, outdated, customised, missing, invalid, unreadable
pub fn summary(wiring: &[Wiring]) -> String;    // the section `connect` and `doctor` print
pub struct Conflict { pub path: PathBuf }                  // the file changed since `base`; inside anyhow::Error
pub struct ReadOnly { pub path: PathBuf, pub field: String } // this build would drop `field` (a JSON pointer)
// fsutil.rs
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()>;
// style.rs
pub struct Style { .. }  // my-style.toml; Style::load(&Path), save, apply_to(&mut Project)
pub fn add_rule(path: &Path, rule: &str, user_words: &str) -> Result<()>;
pub fn rules(path: &Path) -> Result<Vec<String>>;
// config.rs
pub fn home() -> PathBuf;   // ~/.veecut or VEECUT_HOME
pub struct Config { .. }    // Config::load(), save(); skills, agent commands and selections, transcription defaults
// Config::agent_selection(kind) resolves per-agent defaults; set_agent_selection(kind, selection) changes the saved choice.
// [agent] connected = ["claude", "codex", "deepseek"]: the agents the person connected, in the order requests try them.
// VeeCut checks, starts and offers only these. Config.agent.connected() reads it; connect_agent(kind) adds one at the end, but
// before the providers that bill a key; put_first(kind) and disconnect_agent(kind) change it; fallback_for(first) is the others.
// first_agent(free_hand) gets a request that names nobody, with a free hand the first that can have it; None until there is one.
// takes(kind, free_hand) says whether an agent can have one: no custom command can.
// `default` and `fallback` of 0.5 and before are only read, for their place in that order.
// [higgsfield] connected = true lets Studio start the Higgsfield CLI.
// [speak] voice = "Ximena": the voice of a script that names none, in the languages it speaks.
// [voices] agents_may_pay = true lets agents use the voices of a service with the person's key (default false);
// voices of Higgsfield cost credits and follow [higgsfield] agents_may_spend instead.
// [studio] guide = false keeps Studio's First steps from opening by itself (Config.studio.guide, default true).
// [studio] reduce_motion = true | false overrides the system's setting (Config.studio.reduce_motion).
// [studio] text_size = "small" | "medium" | "large" (TextSize::zoom: 1.0, 1.15, 1.3); Settings in the top bar saves it.
pub fn load_dotenv(root: &Path); // provider-key allowlist only; inherited values win; other keys warn by name
pub fn provider_key(name: &str) -> Option<String>; // a key saved this run, else the environment's, else .env's
pub fn given_key(name: &str) -> Option<String>; // the same, but None for a key that is only in the environment
pub fn valid_key(value: &str) -> bool; // printable ASCII without spaces, quotes, `#` or `\`
pub fn save_key(root: &Path, name: &str, value: &str) -> Result<()>; // allowlisted names only
pub fn remove_key(root: &Path, name: &str) -> Result<()>;
// Keys of model providers are in home()/agent-keys.env, for all workspaces: agent_key, save_agent_key, remove_agent_key (crate only).
// agent/
pub enum AgentKind { OpenCode, Claude, Codex, Antigravity, Gemini, Grok, Qwen, Hermes, OhMyPi, Acp, Key(Provider) } // written as its name()
impl Provider { // agent/keys.rs: a model provider the person has a key for, one row in PROVIDERS
    pub fn page(self) -> &'static str;                  // where to get a key
    pub fn has_key(self) -> bool;                       // given to VeeCut; one in the environment does not count
    pub fn check_key(self, key: &str) -> Result<bool>;  // asks the provider, which costs nothing
    pub fn save_key(self, key: &str) -> Result<()>;
    pub fn forget_key(self) -> Result<()>;
}
pub unsafe fn forget_keys(); // first in main: takes the providers' keys out of the environment of a command that an agent runs
pub enum Readiness { Ready, NotInstalled, SignedOut, NeedsModel, CheckFailed, Unverified }
pub struct AgentStatus { pub kind: AgentKind, pub readiness: Readiness, pub detail: String, pub fix: Option<String>, pub command_override: bool }
pub fn detect(kinds: &[AgentKind]) -> Vec<AgentStatus>; // bounded, read-only sign-in/config probes; starts only these programs
pub fn installed(kind: AgentKind, config: &Config) -> bool; // looks for the program and starts nothing
pub struct About { pub account: &'static str, pub sends_to: &'static str, pub own_tools: bool } // told before connecting
pub struct Everywhere { pub kind: AgentKind, pub file: PathBuf, pub entry: String, pub commands: Option<Commands>, pub state: EntryState }
pub enum EntryState { Absent, Ours { workspace: Option<PathBuf> }, Different, Unreadable }
impl Everywhere { // "Use in any folder": `veecut mcp` in the agent's own user settings
    pub fn offers(kind: AgentKind) -> bool; // OpenCode, Claude, Codex, Antigravity and Hermes
    pub fn plan(kind: AgentKind, root: &Path) -> Result<Option<Self>>; // reads the settings file
    pub fn add(&self) -> Result<()>;    // the agent's own command, then the file is read again
    pub fn remove(&self) -> Result<()>; // only an entry that is VeeCut's
}
pub struct Stop; // Clone + Default; one per run or run_with_fallback call. stop() ends the running agent's process group/job and keeps later agents of the call from starting.
pub enum Outcome { Finished(std::process::ExitStatus), Stopped }
pub enum FailureKind { NotInstalled, SignedOut, Limit, ModelUnavailable, Refused /* an error of the model's provider with no kind of its own */, Blocked /* not started in this workspace */ }
pub struct Unavailable { pub agent: AgentKind, pub kind: FailureKind, pub message: String } // travels inside anyhow::Error; downcast_ref::<Unavailable>()
pub struct Selection { pub model: Option<String>, pub effort: Option<String> }
pub struct Usage { pub input_tokens: u64, pub output_tokens: u64, pub cached_tokens: u64, pub first_request_input_tokens: Option<u64>, pub cost_usd: Option<f64>, pub free_plan_quota: bool, pub turns: Option<u64>, pub context_tokens: Option<u64>, pub context_capacity: Option<u64>, pub model: Option<String> /* the one that answered, as Claude and ACP agents name it */ }
pub enum StepKind { Command, Edit, Frame, Read, Render, Search, Tool, Error }
pub enum PlanState { Pending, InProgress, Done, Cancelled }
pub struct PlanItem { pub text: String, pub state: PlanState }
pub enum Output {
    Answer(String),
    Log(String),
    Usage(Usage),
    Rendering(bool),
    Step {
        id: String,
        kind: StepKind,
        label: String,
        detail: String,
        start: Option<Instant>,
        end: Option<Instant>,
        ok: Option<bool>,
    },
    Plan(Vec<PlanItem>),
    Switched { to: AgentKind, after: Unavailable }, // run_with_fallback gave up on after.agent; what follows comes from `to`
}
pub struct Request<'a> { pub prompt: &'a str, pub words: &'a str, pub project: Option<&'a Path>, pub free_hand: bool, pub skills: &'a [String],
    pub saved_model: bool } // From<&str>; the project goes to every command and MCP server of the run; saved_model: a retired free model may give way
pub fn run(ws: &Workspace, kind: AgentKind, request: Request<'_>, selection: &Selection, stop: &Stop, on_output: &mut dyn FnMut(Output)) -> Result<Outcome>;
pub fn run_with_fallback(ws: &Workspace, kind: AgentKind, request: Request<'_>, selection: &Selection, fallback: &[AgentKind], stop: &Stop, on_output: &mut dyn FnMut(Output)) -> Result<Outcome>;
pub fn sign_in(kind: AgentKind) -> Result<std::process::ExitStatus>; // the CLI's own sign-in in this terminal, run in own_folder(); AgentKind::sign_in_command() names it
pub const AGENT_RUN_ENV: &str = "VEECUT_AGENT_RUN"; // set in every agent `run` starts, "mcp" in `veecut mcp` of any other
pub const AGENT_PROJECT_ENV: &str = "VEECUT_AGENT_PROJECT"; // the folder of the run's project, when it has one
pub fn run_project() -> Option<PathBuf>;
pub const AGENT_WORKSPACE_ENV: &str = "VEECUT_AGENT_WORKSPACE"; // the run's workspace, the only one its commands open
pub fn run_workspace() -> Option<PathBuf>;
pub fn end_with_the_run(server: bool); // called by main: ends this program once the person stopped the run it belongs to
pub fn in_agent_run() -> bool;       // either of them
pub fn started_by_veecut() -> bool;  // "1": nobody can answer its questions
pub struct NoteAnnotation<'a> { pub region: Option<Rect>, pub frame_path: Option<&'a Path> }
pub fn studio_prompt(
    project: &Path,
    note: &str,
    playhead: Option<(f64, f64)>,
    selected: &[SelectedItem<'_>],
    annotation: Option<NoteAnnotation<'_>>,
) -> String;
pub fn known_models(kind: AgentKind) -> Vec<ModelChoice>;
pub fn lists_models(kind: AgentKind) -> bool; // whether its program can name its models
pub fn models(kind: AgentKind) -> Result<Vec<ModelChoice>>; // bounded: `opencode models`, `agy models`, `codex debug models`, or an opened ACP session
pub fn efforts(kind: AgentKind, model: Option<&str>) -> Vec<EffortChoice>;
pub fn streams_answer(kind: AgentKind, custom_command: bool) -> bool; // the reply arrives in fragments that join without line breaks
impl AgentKind {
    pub fn about(self) -> About;
    pub fn cost_note(self) -> Option<&'static str>; // what a reported cost means, e.g. "API equivalent"
    pub fn check_covers(self) -> &'static str;      // what the readiness check proves, so a pass is not read as a working run
}
```

Agents run in a separate Unix process group or a Windows Job Object. Stop and CLI Ctrl+C
terminate that group/job, reap the agent and drain output before reporting Stopped. Studio
also stops its agent on exit. Claude Code, oh-my-pi and others start each shell command in a group of
its own. Stop ends those too: `Group::kill_all` follows the parent list of `ps` from the agent down
before it kills the group. A `veecut` command whose parent has gone already ends itself: a run
holds a lock on a small temporary file (`process::Leash`) whose path is the value of
`VEECUT_AGENT_RUN`, and `end_with_the_run`, which `main` calls for every command but `studio`, waits
for that lock on a thread. When the run was stopped or failed, or VeeCut is gone, it kills its own
process group, the speech model and ffmpeg included. After a run that ended by itself the file says
so, and a command left in the background finishes. `veecut mcp` has no path; it ends when the agent
that started it is gone.
Studio and the evaluation harness share `agent::studio_prompt`. It names the ways in this order,
and so do the MCP server's `instructions` and the skill: `do` with the user's own words, `cut-phrase`
for spoken words (with optional `--occurrence`, and `transcript-search` to list matches), `ops` for
anything else, with `status --json` and `schema`. Each command in it names the project with `-p`: without that the
project changed last would change. The prompt also says that new clips of a long recording
are made with `edit --kind clips --about`, or an agent puts them one after another in the open project,
and that each command is run by itself: `cd …; veecut … | python` is refused in a run of Claude. The prompt asks for a short reply and forbids render
or opening a video unless requested. A note can include the playhead, selected item IDs and
a normalized region. If the user includes a check frame, the prompt gives its project-relative
PNG path, not the image bytes.
Tool discovery and the agent's PATH prepend the executable's directory only for `veecut`
and `veecut-studio` product binaries. Evaluator and test binaries leave the usual search
order intact, so a neighbouring stale `target/debug/veecut` does not shadow the installed CLI.
Codex, OpenCode, Claude, Antigravity and ACP structured output separates answers, tool logs and
usage. It also reports tool activity and checklist updates when emitted by the CLI.
Antigravity and ACP agents stream answer fragments verbatim; Antigravity reads token totals
from the final result. Plain-output drivers and custom commands do not produce steps or plans.
A running step has no `end` or `ok` value. Studio keeps the last 140 step rows, with duration
when known. `context_tokens` and `context_capacity` are how full the agent's context window is,
as ACP's `usage_update` reports it; they are not added to the billed token counts.
Input tokens exclude cached tokens; `Usage::total_tokens` adds input, output and cached once.
`first_request_input_tokens` is the first model request's input, including cache reads and
writes once, not the run's cumulative input or total. It is `None` when unreported and
omitted from serialized output. Claude uses the first main-thread assistant usage event;
Codex reads the first `token_count` event's
`last_token_usage.input_tokens` from the native rollout identified by `thread.started`.
Codex's value already includes cached input. ACP agents, Gemini CLI and Antigravity do not report
first-request input through these integrations. OpenCode 1.x counts only its last model request, so
its tokens stay unknown too. Missing usage or cost stays unknown. For Antigravity Hydrogen,
the usage line notes that a free plan quota is available without claiming the user's run was free.
Studio keeps the latest note, reply, usage and result outside the folded log.
Claude, Codex and Antigravity readiness includes read-only sign-in checks. Antigravity uses
`agy models` with a 15-second timeout. Hermes runs `hermes acp --check` (20 seconds), which proves
that it can talk to VeeCut and nothing about its provider. Grok Build and Qwen Code have no such
command, so VeeCut opens an ACP session without a server or a prompt and ends it (20 seconds): a
signed-out agent refuses it. The same session names their models. Checks, model lists and sign-ins
run in `~/.veecut/agent-config` (`own_folder`), never in the folder VeeCut was started in: that can be
a workspace from somebody else, with settings for the agent in it. A free hand cannot write there.

Nothing picks an agent for the person. Until `[agent] connected` lists one, `veecut agent` without
`--with` names the choices and stops, and `doctor`, a bare `connect` and Studio start none.
`veecut connect NAME` and Studio's Connections window add an agent once its check passes.
`veecut disconnect NAME` and Disconnect take it out and leave its own sign-in alone; the key of a
model provider was given to VeeCut, so it is removed.

There is no default agent either. A request that names nobody goes to the first in `connected`, and
the others stand in for it in that order. Providers that bill a key come after the rest until the
person puts one first. Up to 0.5 the first connected agent was saved as `default` and only those in
`fallback` stood in; `connected()` puts these first, in that order, and the next save drops both
settings. A file from before the list counts a custom command, a saved model, a fallback, or a
default other than the `opencode` that VeeCut used to write by itself.

Model and effort choices live in `[agent.selection.<agent>]` in `config.toml`. Callers resolve the
config selection and apply per-run overrides before calling `run`; an absent effort in `Selection`
means the agent's default. Without a chosen model, OpenCode runs on the first of
`opencode/hy4-flash-free` and `opencode/deepseek-v4.1-flash-free` that its session offers: free
models whose providers keep no prompts. OpenCode's own free models come and go, so a saved one that
is gone gives way to these two (`Setup::gives_way`); one named for the run with `--model`, or for a
trial of `veecut-eval`, does not. When it offers neither, or not any other chosen model, the run
fails before the prompt goes out, never on a model nobody chose. OpenCode readiness runs `opencode
models` (5 s bound) and reports `needs a model` when the one a run would use is not listed; a slow, failing
or empty list stays `unverified`, which can run. Antigravity defaults to `gemini-4-hydrogen-medium`;
other agents use their CLI defaults. A custom command vector takes precedence and runs unchanged,
without added context, model, effort or output flags. A failure the CLI itself reports is the run's
error: the next step first, then the CLI's own words, 600 characters at most. VeeCut reads Claude's
`result` with `is_error` and its assistant-level `error` code, Codex's `turn.failed`, an ACP agent's
JSON-RPC errors, and Antigravity's final `result`. Assistant text, tool output, plain-output drivers
and custom commands are never read for this, so a reply that quotes "rate limit" cannot fail a run.
When the kind is certain the error is `Unavailable`: `NotInstalled`, `SignedOut` (also a rejected
saved sign-in or key), `Limit`, `ModelUnavailable`, `Refused` for any other error of the model's
provider, or `Blocked` when VeeCut does not start the agent in this workspace. OpenCode 1 has one name for all of these, `APIError`, so after one in a provider's run
VeeCut asks the provider whether it still knows the key. Anything else stays an ordinary error, and an
exit with no reported failure stays `Finished(status)`. The default OpenCode driver also ends the
attempt at once on a used-up free allowance or an unavailable model and keeps the usage received so
far. Only emitted stdout/stderr errors are observable; private OpenCode log entries are not read. An
Antigravity run whose final result lists `denied_actions` fails even when `agy` exits zero, and
names the command lines its permission check refused.

`run_with_fallback` is `run`, then each agent in `fallback`, each with its own saved selection.
The next agent starts only when the last attempt ended `Unavailable`, the caller's Stop was not
used, the next agent is still connected and installed, and every `projects/*/project.json`, the
request's own `project.json`, `my-style.toml` and `my-rules.md` is byte for byte what it was before
that attempt, so no agent repeats another's edit. If the project changed, no other agent starts and the error says so; if its
state cannot be read, the failed attempt's error is returned as it is. `Output::Switched` goes
out just before the next agent starts; a fallback agent that fails without any output and is not
`Unavailable` ends the call with "could not start".
`Output::Usage` stays a running total for the call: an attempt that used no tokens adds
nothing, and when two attempts both used tokens the summed cost is unknown. When the chain
runs out, the error is that of the last agent tried. The callers pass the other connected agents, Studio
those whose last check passed; `--no-fallback` passes none. `veecut-eval` calls `run`, so an
evaluation always measures the named agent.

No agent starts in a workspace with a link to a place with keys or to a folder around one
(`keys::link`: `.env`, `agent-keys.env`, and what Free hand keeps secret, such as `.ssh`). OpenCode
and Grok Build read through links, and a workspace can come from anybody. It is looked for once for
each request and is `Blocked`, which pauses Studio's queue. A workspace that is around such a place,
such as the home folder, is not searched: its agents can read there without a link.

Every agent `run` starts has `VEECUT_AGENT_RUN` set, to the path of the run's file. The `veecut mcp`
that VeeCut registers for a run of Claude, Codex or an ACP agent has `1`, because some agents pass
their MCP servers no environment. `VEECUT_AGENT_PROJECT` goes the same two ways, and
`VEECUT_AGENT_WORKSPACE` to the agent: a command of the run opens no other workspace. Claude waits up to an
hour for a command and has no background tasks, monitors or wake-ups, because a `-p` run ends with its turn.
A `veecut mcp` without it was started by the person's own agent and sets `mcp` for itself, since only
agents call it. `veecut studio` takes it off: a person sits at the window. With either value:

- `veecut agent`, `veecut connect` and `veecut init` refuse to run, and `veecut doctor` checks no agents.
- `veecut skills install`, `add`, `update` and `remove` refuse, and a catalog refresh never
  installs updates, whatever `auto_update` says. A skill's instructions steer every later run, so
  only a person changes them.
- Higgsfield needs `[higgsfield] connected = true`, and paid jobs `agents_may_spend = true` too.
  Once connected, price checks and `veecut generate wait`, which costs nothing, stay open. A
  `--image` must be inside the workspace, as over MCP.
- The `--out` of `frame`, `frames`, `render`, `say` and `music`, `render --audio` and the text files of
  `say`, `edit --script` and `edit --copy` must be inside the workspace after following links, as over
  MCP.
- A voice that costs money needs `[voices] agents_may_pay = true`. With the value `1`, no voice is
  downloaded either.
- `veecut record` and `veecut voices --my-voice` refuse.

This stops a mistaken or misled agent, not a hostile one: a command line can unset the variable.

Studio checks each connected agent after its first frame, and again on that agent's Check again,
after its Sign in, or when a run found that it cannot work (`AgentChecks` in `services.rs`). Every
check has a ticket, so an answer that comes after Cancel, Disconnect or a newer request changes
nothing. Sign in replaces `connect.command` (macOS) or `connect.cmd` (Windows) in `~/.veecut/` with
a new file and opens it, which runs `veecut connect <agent>` in a terminal; on Linux it copies the
command. The agent is checked when the window regains focus after that. Model discovery starts only
for the agent whose model picker is shown, once until its next check. Built-in choices
remain available while discovery runs. An agent's check and its discovery wait for each other
because both may run `opencode models` or `agy models`; duplicate discovery requests share the
pending result. Picking an agent in the prompt box and "Use first" on its card both put it first in
`[agent] connected`. The prompt box and the top bar name the agent that would take a request now
(`Services::taker`), by the last checks.

Codex discovery reads `codex debug models` through the bounded command runner. Only
`visibility: list` entries are offered. Their exact slugs become `-m` arguments, and
`input_modalities` supplies the picture badge. An unlisted saved ID stays selected
in the picker. A warning above Send names it when Codex will take the note, even
with settings closed. Older CLIs that cannot report a catalog get the built-in suggestions.
Neither discovery nor a sign-in check proves that a selected ID will accept a run.

Claude `ultracode` maps to `--effort max --settings '{"ultracode":true}'` and adds `Workflow`
to the allowed tools. The picker labels its roughly fivefold token cost. Antigravity passes
`--effort` for a per-run override or uses the model's suffix. Gemini CLI has no effort flag.
Custom model IDs remain accepted.

#### ACP agents (`protocol/acp.rs`)

OpenCode 1.x and 2.x (`opencode acp`), also for providers with a key, Grok Build (`grok agent
stdio`), Qwen Code (`qwen --acp`), Hermes Agent (`hermes acp`), oh-my-pi (`omp acp`) and one agent named in `[agent] acp = [...]` speak the [Agent Client
Protocol](https://agentclientprotocol.com/protocol/v1/overview.md) version 1 over stdio. VeeCut
sends `initialize` with no client capabilities (no file system or terminal, so the agent uses its
own tools), then `session/new` with the workspace as `cwd` and VeeCut's MCP server (`veecut mcp
--workspace <dir>`, since an agent may start it in another folder), then `session/set_config_option`
for a model or effort the session does not have yet, then the prompt as `session/prompt`. The server
is called `veecut`, and `veecut-app` for Grok, which would take the `veecut` entry of the workspace's
`.grok/config.toml` for the same one.
Only ACP drivers keep the agent's stdin open; a bounded writer sends VeeCut's requests and replies,
and Stop sends `session/cancel` before it closes stdin and ends the process group. Hermes works in a
background service of its own, so its process gets a moment to pass the cancel on. `authenticate` is
sent only for a method that uses credentials already saved (omp's `agent`, or `cached_token`); an
interactive sign-in is never started.

Permission requests are answered by one rule that mirrors Claude's allowed tools: `allow_once`
for VeeCut's MCP tools, a shell command that runs `veecut` alone, and reading a file of the
workspace, links followed, other than `.env`; `reject_once` (or `cancelled` when it is not offered) for everything else, and never an
"always" option. A refusal is a failed step and the run's error, ahead of any error the agent
reports after it. The rule reads the agent's own description of the call, so it is not a
sandbox. omp 18.8.3 asks only for `bash`, `edit`, `delete` and `move`; its MCP device writes and
its `eval` cells run without asking, under omp's own settings. omp's tool calls carry no tool
name: a device write shows as kind `execute` with the path `xd://mcp__veecut_<tool>`, which
VeeCut reads as that VeeCut tool.

A JSON-RPC error is typed by its code and data alone: -32000 is "signed out", and limit and
model errors come from tags and the HTTP status in `data`, never from the message. Stop reasons other than
`end_turn` fail the run in plain words. `[agent] omp = [...]` replaces the default command and
then, like any custom command, skips the model and effort flags.

#### Per-run agent context

Default drivers keep VeeCut workspace instructions and skills while limiting unrelated
user context through process arguments and environment variables. Global files and OAuth
credentials are not changed. Custom command overrides bypass these restrictions.

| Agent | Per-run settings | Limits |
| --- | --- | --- |
| Claude | `--permission-mode dontAsk` with an allow list, unpicked skills off, `--setting-sources project,local --strict-mcp-config`, explicit VeeCut-only `--mcp-config`, `--settings` with hooks and skill shell lines off, `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` | May use VeeCut's MCP tools and the `veecut` command and read the workspace's files, links followed, `.env` aside; anything else is refused. User settings, plugins, hooks, skills and `CLAUDE.md` are excluded. User-level `apiKeyHelper`, environment and provider settings are also excluded. OAuth login stays available; VeeCut does not use API-key-only `--bare`. |
| OpenCode | Deny rules for all but VeeCut's tools and reading, and workspace `.agents/skills`, through `OPENCODE_CONFIG_CONTENT`; the same rules once more for its own agent `veecut`, the `default_agent`; `OPENCODE_DISABLE_CLAUDE_CODE=1`, `OPENCODE_DISABLE_EXTERNAL_SKILLS=1`, `OPENCODE_DISABLE_PROJECT_CONFIG=1`, `OPENCODE_PURE=1`; `XDG_CONFIG_HOME=~/.veecut/agent-config`, a folder no workspace reaches and no free hand can write to. `OPENCODE_TEST_HOME` is that folder too, or OpenCode 1.x would load `~/.opencode`; no other `OPENCODE_*` of VeeCut's environment but the sign-in, the password of its local server, the data and the program (`left_out`). `opencode models` gets all that but the rules | Global and workspace config, plugins and MCP servers are excluded; VeeCut's MCP comes in `session/new`. Sign-in data stays in its original data directory; credentials are not copied. Providers defined only in global config are unavailable. It has no shell, also not for `veecut`, and no `grep`, which shows `.env`. |
| Provider with a key | OpenCode as above, `enabled_providers` with this one alone, and its key in the one variable OpenCode reads it from | The model is the person's choice, or the newest of a family that costs little (`keys.rs`), as `opencode models --verbose` lists them. No other agent gets the key, and `veecut` takes it out of its own environment before it starts a program. No free hand: a program could read the key. |
| Grok Build | `--permission-mode default`, `--deny` for `Bash`, `Grep` and reading `.env` and `agent-keys.env`, `--no-subagents --disable-web-search --no-memory --no-auto-update`, `agent --no-leader stdio` | No shell and no search, because Grok runs reading commands without asking and could read any key with them. It reads files anywhere on the computer without asking, those two names aside, and no option holds it to the workspace. Its code tool goes by the same rules and has no network. A folder the person has not trusted in Grok gives it no settings, servers, hooks or `AGENTS.md`, so the prompt names that file. |
| Qwen Code | `--approval-mode default --allowed-mcp-server-names veecut --extensions none`, `QWEN_CODE_SYSTEM_SETTINGS_PATH` with `~/.veecut/agent-config/qwen-settings.json`, `QWEN_CODE_LEGACY_MCP_BLOCKING=1` | The settings file switches off its shell, search, file changes, subagents, hooks and 35 tools that move the mouse and type, and puts VeeCut's tools straight in the list. The variable makes it wait for VeeCut's server before the first request. Without the settings file, or in a workspace with `.qwen/` or other settings in `.env`, which can allow programs without a question, it does not start (`Blocked`). |
| Codex | `--sandbox read-only`, `--ignore-user-config`, `-c skills.include_instructions=false`, `-c 'mcp_servers.veecut={command="veecut",args=["mcp"],default_tools_approval_mode="approve"}'`, developer instructions, and web search, apps, plugins and other features off | VeeCut's MCP tools make every change. Authentication remains available. The global skill catalog is omitted; workspace `AGENTS.md` points to the VeeCut skill by path. User config defaults, including model, network access and service tier, do not apply; `~/.codex/AGENTS.md` still loads. |
| Antigravity | `--mode accept-edits`, `--settings '{"permissions": ...}'` | Keeps global settings. A headless shell command without an allow rule ends the run. A per-run `permissions.allow` replaces the saved list, so VeeCut passes the saved `permissions` object with `command(veecut)` added, for that run only. `~/.gemini/antigravity-cli/settings.json` is read, never written. If it cannot be parsed, VeeCut passes no settings and readiness asks for the rule. No helper commands are added. |
| Hermes Agent | `hermes acp` as it is | VeeCut MCP comes in `session/new`. Hermes keeps its own provider, model and tools, which `~/.hermes/config.yaml` decides, so its card says it has tools of its own. ACP support is a separate part of its installation; readiness gives the command that adds it. |
| oh-my-pi | `omp acp`, with `--model` and `--thinking` for a chosen model and effort | VeeCut MCP comes in `session/new`. omp keeps its own settings, skills, sign-in and tools, and VeeCut's permission rule covers only the calls omp asks about. Readiness checks only that `omp` is installed. |
| Other ACP agent | The `[agent] acp` command as written | Nothing is added but VeeCut MCP in `session/new`. Its sign-in is the agent's own business. |
| Gemini | `-e none --allowed-mcp-server-names veecut`, and `--skip-trust` only when `.gemini/` holds nothing but VeeCut's own server and `.env` nothing but VeeCut's keys | Trust lets Gemini load a folder's settings, hooks, commands and `.env`. With anything else there, the person's own answer in Gemini decides, and an untrusted folder ends the run with Gemini's message. No flag disables user skills, `GEMINI.md` or user hooks. Signed-in execution has not been verified. |

#### Styles and skills in a run (`agent/picks.rs`)

A run knows of an installed style or skill only when the person picked it. `Picks::of` sorts the
folders of `skill_dirs()`: *asked* (named in `Request::words`, what the person typed, see `names_it`,
or given with `Request::skills`), *applied* (in the project's `style_parts`, by its whole id) and
*hidden*. Asked ones are named
before the prompt with their `SKILL.md`; applied ones only with a free hand, so that a small note on
a styled edit does not load the whole style. Claude gets `skillOverrides: off` for the hidden ones in
`--settings`, OpenCode only the folders of the others in `skills.paths`, and Codex lists no skills at
all. The remaining agents list what they find; the prompt and the VeeCut skill tell them. The built-in
looks and `veecut skills new` carry `disable-model-invocation: true` for agents a person starts.

`skills::goes_with` suggests what helps with a picked one, by shared words in names and descriptions:
installed skills, add-ons and SAFE catalog entries. It never installs or uses anything.

#### Free hand (`agent/free_hand.rs`)

`Request::free_hand` (`[agent] free_hand`, `veecut agent --free-hand`, the switch under the agent's
name in the prompt box) lets a default command write files and run programs. Only a person sets it.
Claude gets `Bash,Edit,Write` as allowed tools, Codex `--sandbox danger-full-access`, OpenCode `bash`
and `edit`, and an ACP permission request is granted. What holds the run is one lock around the agent
and all it starts: `sandbox-exec` with a profile that denies every write and opens the workspace,
temporary folders, the agent's own state, the keychain, VeeCut's folder and `~/.cache/hyperframes`.
Shut again inside those: `inbox/`, `my-sounds/`, files the projects use outside `projects/`, other
projects when the request names one, and what starts programs or changes settings later (`LOCKED`,
`own_files`, VeeCut's `config.toml`, `tools/` and `programs/`). Folders above a locked file cannot move. Keys, mail, messages
and Safari cannot be read. Apple events and the programs that launch others outside the lock are
denied. Paths go in as `-D` parameters, never into the rules.

- The keychain has to stay writable: an agent that renews its sign-in and cannot save it is signed
  out for good.
- macOS allows no sandbox inside a sandbox. So Codex runs without its own, and Chrome without its
  own (`HYPERFRAMES_CHROME_SANDBOX=0`).
- npm, uv, bun and pip caches point to `~/.veecut/free-hand/`, so nothing a run fetched is what the
  person runs later. OpenCode's config folder is there too, and
  its cache, which holds its list of models and programs it starts, is read-only. Two places stay shared:
  `~/.cache/hyperframes`, which has its browser, and Claude's `~/.claude.json`, which it cannot work
  without.
- Other systems, other agents and custom commands refuse before anything starts, and the fallback
  chain leaves out agents that cannot be locked.
- This is not a boundary against a hostile program: reading other files and the network stay open.

`skill/reference/free-hand.md` is what the agent is told. It goes into the prompt whole, because an
older workspace does not have it. The HyperFrames version in it is pinned; change it after a real
render under the lock.

#### Agent modules (`agent/`)

`mod.rs` holds `AgentKind`, `run`, the fallback loop and sign-in. Each agent is one file
(`opencode.rs`, `claude.rs`, `codex.rs`, `antigravity.rs`, `gemini.rs`, `grok.rs`, `qwen.rs`,
`hermes.rs`, `oh_my_pi.rs`, `acp.rs`) with one `const SPEC: Spec` (`spec.rs`): its names, what a person is told before
connecting it (`About`), program, install hint, sign-in command, default command with its lean
arguments and environment, readiness probe, models, efforts and per-run preparation, as data and
`fn` pointers. `keys.rs` has one row for each model provider with a key: its names, the variable
OpenCode reads the key from, the model families to start on, the page with keys and the address that
checks one. `AgentKind::spec()` picks among them. Each wire
format is one module in `protocol/` (`plain`, `claude`, `codex`, `antigravity`, `acp`) that owns its
decoding, activity, usage, failure reading and end-of-run rules; `process.rs` starts, stops and
drains the process without knowing the format. `readiness.rs`, `models.rs`, `prompt.rs` and
`decode.rs` hold what the drivers share. `everywhere.rs` puts `veecut mcp` in an agent's own user
settings, with that agent's own command.

Adding an agent that speaks an existing format takes its file with a `SPEC` and tests, the
module line, the enum variant, its entry in `ALL` and its arm in `spec()`. Outside `agent/`,
`config.rs` still has one command field per agent, and the evaluation ladder lists its paid
agents by name. The CLI, Studio and the evaluator ask `streams_answer`, `cost_note` and
`check_covers` instead of naming an agent.

#### Saving and concurrent writers (`fsutil.rs`, `workspace/mod.rs`)

The editor, the CLI and agents write the same files, so every save follows these rules.

- **Whole files.** `project.json`, undo snapshots, `transcript.json`, `my-style.toml`,
  `config.toml`, `skills.lock.json`, the catalog, the notes index and the files `init` maintains
  (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `opencode.json`) are written by `fsutil::write_atomic`:
  an exclusively created, randomly named temp file in the same folder, flushed, then renamed
  over the target. A crash or a full disk leaves the old file whole. A leaf symlink, including a
  dangling link, is replaced without modifying its target or inheriting its permissions.
  Regular files retain their Unix permissions and read-only protection. The parent directory
  must allow creating a sibling temp file; there is no non-atomic in-place fallback.
  Hard links, owner, ACLs and extended attributes are not kept.
- **Flushing.** `F_BARRIERFSYNC` on Apple systems, then `fsync`, and `sync_all` elsewhere; the
  folder is flushed after the rename where the system allows. A file system that cannot flush
  (some network shares) is not an error. Only a real I/O error fails the save.
- **Finished files.** Clips, masks, sounds, recordings and exports get their name through
  `fsutil::put_in_place`, and `write_atomic` renames with `fsutil::rename`. Windows refuses a rename
  while another program holds the new file (os error 32), so both try for two seconds. Every other
  error fails at once.
- **A project that another program has open.** Windows then refuses to replace it with "access denied"
  (5), as it does for a file the person may not change; `fsutil::in_use` tells them apart. That program
  may be writing, so save, undo and redo never wait between reading the file and replacing it:
  `fsutil::when_free` does all of it again, for two seconds at most. What the other one wrote is then a
  `Conflict`, or the step to go back to. `edit_project` runs its closure once, on the file as it is when
  it can be read, so an edit that changes nothing does not wait. Its save compares the file again after
  every wait, and another version is a `Conflict`. `write_atomic` does not wait, because most of what it
  writes was made from what it replaces. An export over an earlier one does (`replace_with`). Studio
  saves on its window's thread, so its autosave asks `in_use` first, and tries again every two seconds
  until the change is saved.
- **One writer per project.** `save_project_if`, `edit_project`, `undo` and `redo` hold an
  exclusive lock on `projects/<slug>/.project.lock`. A lock that cannot be taken is an error
  before anything is read or changed; only a file system without locks saves unlocked. The lock
  is not reentrant: an `edit_project` closure must not save, undo or redo the same project.
- **No stale saves.** A save reads the file once under the lock. `base` is the `revision` from
  `load_project` or the last save; when the file holds other bytes the save fails with
  `Conflict` and writes nothing. `None` saves over whatever is there. Saving the bytes already
  on disk writes nothing.
- **No lossy saves.** A file with a key this build would drop is refused with `ReadOnly`, and
  one with a newer project version with the upgrade message, whatever `base` is.
  `edit_project` refuses before it runs its closure.
- **History.** The bytes just read become a snapshot in `.history/`, then the project is written,
  then redo is cleared and history pruned to 50. A failed write removes the snapshot it staged,
  so the project and both stacks are as before. Undo and redo restore the newest snapshot that
  parses and skip damaged ones. A symlinked or read-only `project.json` is refused by save,
  edit, undo and redo alike, and so is one from a newer VeeCut or with a key this build does not
  know: an undo there would put an old snapshot over the newer build's work and leave that work
  in a redo step this build cannot read. A damaged `project.json` is still replaced by undo.
- **Lists before files.** Removing a note or a skill saves the list first and deletes the files
  after. Changes to `skills.lock.json` hold `.veecut/skills.lock`. The lock carries a `version`;
  one from a newer VeeCut can still be read for listing and is never rewritten.
- **Agent files.** `workspace/harness.rs` holds one table of the files that connect coding
  agents to the workspace. `init` writes every row. In a Markdown or TOML file VeeCut owns one
  marked block, and in a JSON file one key (`mcpServers.veecut`, or `mcp.veecut` for OpenCode);
  every other byte is the person's and is kept, including whitespace. A `veecut` entry the
  person changed is kept and reported as customised. A file that cannot be parsed is left
  alone and reported. The built-in skill folders are VeeCut's own and are replaced whole.
  `harness::check` only reads files: it never starts an agent, trusts a folder or approves a
  server. [harnesses.md](harnesses.md) lists which agent reads which file and what was checked
  against the real CLI.
- **Outputs.** `Workspace::check_output` is the one guard for a file a command writes at a
  path the caller chose (`frame`, `frames`, `render`, `render --audio`, `say --out` and
  `music --out`), asked before the file is made. After following links it refuses `inbox/`,
  `.veecut/`, the skill roots, a file that is in `my-sounds/` already, any project's `project.json`,
  transcripts and history, `my-style.toml`, `my-rules.md`, `skills.lock.json`, `.env`,
  `.gitignore`, the agent files above, any file a project uses as an asset, an existing
  folder, and a link whose target is missing.
- **Words.** `workspace::read_words` is the one reader of a script, lines or lyrics from a text file:
  `say`, `edit --script`, `edit --copy`, the texts in a folder and Studio's start screen. Words end up
  on the screen, at an agent's company and at the company of a voice, so it refuses hidden files (and,
  in a workspace, anything in a hidden folder), also behind a link, and a link in a workspace that
  leads out of it. A folder that a person linked to another disk stays usable. `Workspace::check_words`
  also holds an agent to its workspace. A new way to read words from a path goes through these two.
- **Commands to paste.** `recipes::quoted` and `quoted_path` write every argument of a command VeeCut
  suggests, for the shell of this system. File names and spoken words can come from somebody else.
- **Files a project names.** `fsutil::read_up_to` reads `.cube` files and fonts: regular files only,
  and no more than a limit.

Callers: short CLI and MCP edits (`ops`, `cut-phrase`, `captions`, `note`, `sources`) run inside
`edit_project`, so they always apply to the current project. Long ones (`add`, `skills apply`,
`cutout`, `clip`, `beats`, `fetch`) compute from a `load_project` snapshot, then apply their ops inside
`edit_project` with a check that what they read is unchanged; otherwise they fail with "The
project changed while this command ran" and save nothing. Studio saves with the revision it
loaded. On a conflict it takes the version on disk and keeps the unsaved edit as
`.history/studio-unsaved-<time>.json`, as it does when it notices an outside change first, or when
the last save before quitting fails. If that copy cannot be written either, the edit stays open and the
window asks before it is left. `Studio::finish_typing` puts what is still being typed into the edit
before it is saved, exported, sent along or left. When that project is opened again and the kept edit is newer
than `project.json`, Studio offers it ("Bring it back" is one undo step); once answered the file is
renamed `studio-seen-<time>.json`. A
project that loads `ReadOnly` opens in Studio for playing and exporting and refuses edits. Two
Studio windows on one project can still overwrite each other's notes index.


### `skills`

```rust
pub struct Catalog { pub source_commit: String, pub fetched_at: DateTime<Utc>, pub categories: Vec<Category>, pub entries: Vec<Entry> }
pub struct Entry { pub repo: String, pub url: String, pub stars: u32, pub description: String, pub security: String, pub categories: Vec<String>, pub tested: bool }
pub fn sync() -> Result<SyncReport>;                       // fetch the awesome list, write ~/.veecut/catalog.json
pub fn load_catalog() -> Result<Option<Catalog>>;
pub fn auto_sync_if_stale(config: &Config) -> Option<Result<SyncReport>>;
pub fn auto_sync_and_update(ws: &Workspace, config: &Config) -> Option<Result<(SyncReport, Vec<UpdateReport>)>>;
// After that daily sync the CLI names installed SAFE GitHub skills with a newer commit (UpdateReport::available)
// and writes nothing. It installs them only with [skills] auto_update = true (default false).
pub fn search<'a>(catalog: &'a Catalog, query: &str, category: Option<&str>) -> Vec<&'a Entry>;
pub fn install(ws: &Workspace, repo: &str, force: bool) -> Result<InstallReport>; // non-SAFE entries need force or safe_only off
pub fn update(ws: &Workspace, repo: Option<&str>) -> Result<Vec<UpdateReport>>;  // UpdateReport { .., skipped: Option<String> }
// One head lookup per GitHub repository on the branch recorded at install (details only for an old entry or
// when an update installs). It stops asking at the first rate-limit answer and reports the rest as skipped,
// with GITHUB_TOKEN in the workspace .env or the retry time as the way out. A path or link source is read
// again only on a sign of change (folder or archive digest, ETag or Last-Modified). A skill whose files
// changed on this computer is kept and reported; removing and adding it again takes the new version.
pub fn remove(ws: &Workspace, target: &str) -> Result<()>;  // a repo, an added source or one skill name; never a built-in
// skills.lock.json is untrusted input: every persisted skill name must be one safe path component
// and not a built-in skill name, checked before any remove, update or reinstall touches the filesystem.
pub fn installed(ws: &Workspace) -> Result<Lock>;
/// Best catalog entries for a kind of video: SAFE, tested first, then stars. Data-driven, so it
/// follows the catalog as it updates.
pub fn recommended<'a>(catalog: &'a Catalog, kind: VideoKind, n: usize) -> Vec<&'a Entry>;
// add, installed_skills, new_skill and check: see "Skills and look packs".
```

### `recipes`, `qa`

```rust
pub enum ExplainerMotion { Hold, Push, Glide } // serialized as hold/push/glide
pub struct EditRequest { pub kind: VideoKind, pub sources: Vec<PathBuf>, pub broll: Vec<PathBuf>, pub music: Option<PathBuf>,
                         pub bed: Option<Bed> /* music VeeCut makes; a vlog or promo without a song gets Bed::suits(kind) */,
                         pub voice: Option<PathBuf>, pub script: Option<speak::Speak> /* explainer, documentary: spoken first */, pub copy: Option<String>, pub canvas: Option<Canvas>, pub name: Option<String>,
                         pub hook: Option<String>, pub language: Option<String>, pub transcribe: Option<TranscribeOptions>,
                         pub clips: usize, pub about: Option<String> /* clips: words said in them */, pub render: bool, pub find: bool /* documentary: search footage */,
                         pub motion: Option<ExplainerMotion>, pub picture_style: Option<String>,
                         pub skill: Option<String> /* installed look to apply */,
                         pub pace: Option<style::Pace> /* else my-style.toml's */ }
pub fn edit(ws: &Workspace, req: &EditRequest, progress: &mut dyn FnMut(&str),
            approve_pictures: &mut dyn FnMut(&generate::PictureQuote) -> Result<f64>) -> Result<EditReport>;
pub fn edit_until(ws: &Workspace, req: &EditRequest, progress: &mut dyn FnMut(&str),
                  approve_pictures: &mut dyn FnMut(&generate::PictureQuote) -> Result<f64>,
                  cancel: &generate::Stop) -> Result<EditReport>;
// edit_until: `cancel` (set from any thread) is read at every step and before saving, and a
// picture batch (generate::pictures_for_lines_until) checks it before each price check, the
// approval and every new paid job. Unfinished project folders the run created are deleted;
// a project already saved stays. The error is recipes::CANCELLED ("The first cut was stopped").
pub fn check(path: &Path) -> Result<QaReport>; // qa.rs: duration, size, fps, loudness, true peak, black frames, problems
pub struct Loudness { pub integrated_lufs: Option<f32>, pub true_peak_db: Option<f32> }
pub fn loudness(path: &Path) -> Result<Loudness>;                               // the audio alone, without decoding the picture
pub fn check_with(path: &Path, loudness: Option<Loudness>) -> Result<QaReport>; // check, reusing a measurement of this file
// recipes::listen, for an edit made by hand
pub fn listen(ws: &Workspace, dir: &Path, project: &Project, cancel: &generate::Stop, progress: &mut dyn FnMut(&str)) -> Result<Vec<Transcript>>;
pub fn heard(dir: &Path, project: &Project) -> Result<Vec<Transcript>>; // the saved words captions come from
pub fn unheard(dir: &Path, project: &Project) -> Result<bool>; // someone speaks whose words are not saved: listen first
// A clip of a long recording keeps only the words of its stretch. The rest is in projects/.sources/, which every
// recording's words go to: `heard` takes them from there once the clip plays another part.
pub fn whole(dir: &Path, own: &Transcript) -> Option<Transcript>;
// Music under the whole edit the way recipes lay it: repeated, faded, ducked when someone speaks.
// It gets 11 dB down, or more when that leaves it less than 14 dB under a quiet voice.
pub fn music(project: &Project) -> Option<&Asset>;
pub fn set_music(ws: &Workspace, project: &mut Project, dir: &Path, file: &Path) -> Result<()>;
pub fn remove_music(project: &mut Project) -> Result<()>;
// recipes::sample
pub const SAMPLE_NAME: &str = "veecut-sample.mp4";
pub fn install(ws: &Workspace, progress: &mut dyn FnMut(&str)) -> Result<PathBuf>; // draws inbox/veecut-sample.mp4
pub fn is_sample(path: &Path) -> bool; // the tag install writes plus the voice's length (runs ffprobe)
```

`listen` transcribes every recording heard in an edit that has no saved words yet: whatever
`voices::all` finds, on any track. Recordings without speech are left out of the result and get an
empty transcript, so nobody listens to them twice. The first transcript of a project is
`transcript.json`, others are `transcript-<asset>.json`; a saved one is used again. The words of a
file VeeCut made that keeps the time of its source (a clip's own sound, steady, follow) come from
its source. Voice-overs VeeCut made count by the words saved with them.

With `EditRequest.script`, `edit_until` speaks the script, keeps the recording in `footage/` with its
words (`<file>.words.json`) and runs the recipe on it. No pause or repeated word is cut out of it. An
explainer works as with any narration; a documentary has pictures from the first word to the last,
because there is no face to go back to, and refuses to start without `--broll`, `--find` or generated
pictures. Files given with a script are its pictures.

An explicit recipe transcription override bypasses global provider settings. Evaluation
baselines use local transcription with `cpu_only = true`, so configured Groq credentials
cannot cause an upload and whisper.cpp does not use GPU acceleration.
The harness also sets `VEECUT_LOCAL_CPU_ONLY=1` before starting workers. The transcription
entry point honors this process-scoped override in inherited CLI and MCP children, even
when their global config selects Groq.

#### The sample recording (`recipes/sample.rs`)

A 28 s talking head for a first edit with no footage, speech model or network: a 3.4 s pause, a
line said twice, and words for captions. The voice (Kokoro-82M, `assets/sample/voice.m4a`) and
its hand-checked word timings (`assets/sample/transcript.json`) are embedded. `install` draws
the 1280x720 picture in Rust, a round presenter whose mouth follows the loudness of the voice,
pipes it to ffmpeg with the voice, tags the file and renames it into `inbox/`. `is_sample`
reads that tag and checks the length, so a copy, a renamed file or a project asset still
counts while a file only named like it, or a trimmed copy, does not. For the sample a recipe
takes the bundled words instead of starting a transcriber (`Job::transcript`) and the face
box of the drawn presenter instead of running the detector, which does not see a drawing
(`track_face`). The talking-head recipes cut it from 28.0 s to 17.6 s.

#### Explainer motion and narration

`ExplainerMotion` exposes `ALL`, `label()`, `slug()` and `FromStr`. `EditRequest.motion`
defaults to `None`, preserving original recipe motion. An explicit value with another kind
is rejected before project creation. Hold adds no Ken Burns; Push uses smooth centered
1.0x to 1.12x zoom; Glide uses smooth modest zoom with alternating restrained focus.
Explicit modes apply to images and muted visual videos.

`--voice` is authoritative. Otherwise an audio source supplies narration, falling back to
the first video's audio only when no audio source exists. Ordered visuals repeat to cover
narration; a short video repeats within its sentence without shifting the next shot boundary.
Zero-length visuals are rejected. Narration and captions retain coherent timeline times.
All changes use ops, and preview/export share the Rust transform. Character generation,
external renderers and depth/parallax models are outside this recipe.

In Studio the box of the start screen takes the same request: a script or a narration, pictures and
clips, a song, a voice, and More for the shape, style and movement. **Find free ones** sets `find`:
the person's own pictures go to the first sentences, and `recipes/finding.rs` looks for the rest. To see the start screen without starting anything, run
`VEECUT_STUDIO_SHOTS=<empty-dir> VEECUT_STUDIO_NEW_KIND=auto veecut --workspace <ws> studio`; a kind
such as `explainer` instead of `auto` chooses it.

#### The background without pictures (`recipes/scenery.rs`)

`scenery::lay` gives a voice without pictures something to stand on: `canvas.backdrop` runs from one dark
color to another, and the overlay track `project::SCENERY` (`background`, locked) has three ellipses
with a `frame` of the whole canvas, sized and moved by their keys, so nothing counts them as taken
space. The far, middle and near disc go on to another of five arrangements when a sentence begins
(at most every 2.2 s), the near one farther and faster, and drift in between, so no second stands
still. `subjects::topic` picks one of nine palettes by the things that are named; the letters of the
script pick the first arrangement, and the palette when nothing is named. The track is drawn only
where no main clip plays and while the backdrop is a gradient, has no length (`Project::duration`
leaves it out, and captions unless there is nothing else), records no click target, and its shapes are round in every canvas.
Three flat shapes cost far less time and room than a light effect: 22 s in 1080x1920 is about 1.8 MB.
`scenery::follow` lets it go on when the video gets longer.

#### What to search for (`recipes/subjects.rs`, `recipes/finding.rs`)

`Story::of(words)` reads all that is said as one text, without a model. It lists what is named that a
picture can show: everyday things from `THINGS` in English and Tagalog ("susi" is a key), names by
their capital letters, and plain words that stand where a noun stands and are no verb ("farmers still
plant rice"), time, amount or idea. In Taglish an unlisted word counts only when it is spelled as
Tagalog never is. What is named most, and early, is what the video is `about`. That decides the rest:

- A word can mean several things ("apoy" in a recipe is the stove): the row whose topic is that of the
  whole script counts.
- A plain word ("cone", "course", "path") means nothing alone. It goes out as "mayon volcano cone", or
  not at all when there is no one thing the video is about, or only something that is everywhere (rain).
- In a story about one person or place "the church" and "his mother" are not any church and any mother.
- `archives`: NASA and the Internet Archive are asked only when the article about it, or every third
  sentence, speaks of space, flight, the weather or the past.

`footage/wikipedia.rs` answers most of it without a search. `articles` gives the beginning of the
articles about the names, and `Story::settle` believes one only when it speaks of what the script
speaks of: Bennu is also a god. When the name does not lead to the right one, `search` is asked once
("bennu asteroid"). `pictures` gets the picture of each thing: the first of its article, or a
"File:..." of Wikimedia Commons where that is a drawing, a painting or something else. Whoever adds
a row to `THINGS` looks at the picture first. `in_article` gets every photo in the article about the
subject; `finding::shows` leaves out the flags, maps and portraits among them.

`finding::places` gives each thing its stretch: the first of a sentence from the sentence's start, the
next from its own word, at least 0.5 s and at most 4.5 s. A sentence that names nothing shows the
subject, when any picture of that suits (`Story::wide`), unless it asks the viewer to follow or comment.
`Finder` chooses for the subject first. A thing gets a photo of the subject whose title names the
thing, too ("Chicken adobo" for "manok"), else its own. A plain word gets a photo of the subject, best
one that is described with the words around it. Only what is left is searched for: nothing twice, 24
questions at most, no site after a rate limit, two timeouts or three other failures in a row, and
again when the connection itself was gone. `fits` checks what comes back against the script: the
title names the thing, in English, without charts, awards, museum pieces, old years or five words
about something else; a name needs another word of the script beside it; a plain word needs the
subject as well. What is not sure gets no picture and keeps its words on the background.
`illustrate` lays each file on an overlay track for its stretch only, and `faces::aim` keeps faces in
view. Once there are pictures, `below_pictures` puts the words below the middle and makes them a
quarter smaller. The action `find_pictures` does the same for an edit that is there already; with a
speaker on camera it leaves the first 3 s and 3 s between pictures to them. Nothing goes out unless
`find` or that action asks.

#### Missing pictures

`picture_style: Some(...)` enables Higgsfield for Explainer, Promo, MusicVideo and Documentary;
other kinds reject it before creating a project. CLI exposes `--generate-pictures` and optional
`--picture-style TEXT`. It prints the batch count, price, balance and remaining daily allowance,
then confirms on a terminal unless `--yes` was given. These CLI consent flags are excluded from
MCP `edit`; agents use the explicit quote and accepted-credit generation tools.

Explainer generates one picture per surviving narration sentence after the supplied visuals
have each covered one sentence. The narration video's own picture does not count in this mode.
Still motion remains Hold, Push or Glide. Timed B-roll overlays preserve later sentence times
when a generation fails; the large-caption slate remains available for missing pictures.
Opting out keeps the original repeating visuals and merged short-sentence shots.
Promo generates only without footage, one picture per copy line at its existing beat timing.
MusicVideo without footage uses timed LRC, evenly spaced plain lyrics, transcribed lines or
musical sections. Documentary searches first and generates only for lines whose picture runs
have no supplied or found material; those lines are labelled AI-generated in review and credits.

Studio's New edit has a closed row "Make missing pictures (paid, Higgsfield)" for these kinds.
Opened, with Higgsfield connected, it checks the account and a free image quote on a worker, then
shows an approximate picture count and price before starting. Closed, it asks nothing. Its accepted
cap is the estimate times 1.5, bounded by the current balance and daily allowance; each picture must
also fit the per-job limit. Changed form inputs invalidate the estimate. The actual recipe batch
must fit the cap, or no pictures are created. Promo accepts copy and music audio; MusicVideo accepts
optional lyrics and a song without supplied footage.


#### Recipe safeguards (from real-footage QA, 2026-11-04)

- Order of work: a speech recipe (talking heads, tutorial, podcast, clips) checks that its
  recording is a video with sound before it transcribes or creates a project, and refuses with
  `... is not a video` or `... has no audio to transcribe`. Podcast checks every camera and
  `--voice`.
- Loudness: where a peak keeps a mix under its target, the gain goes on anyway, by at most 4 dB more
  than there is room for, and the true-peak limiter holds the peak (`makeup_db`).
- Loudness: a mix with too little sound to measure (nothing above -70 LUFS, or under about
  0.4 s) keeps its level and only the true-peak limiter runs.
- Framing: `Job::finish` aims each main-track clip at the median face centre over its own source
  range (short clips borrow neighbours within 5 s, so one false detection cannot drag the crop);
  zooms without a focus get the median over their stretch. Caption placement protects the full
  detected face box, including the eyes, mouth and chin. The sample supplies a brows-to-chin box.
- Who speaks (`recipes/speaker.rs`): each person's mouth, measured against how much it moves when
  they speak, over the words between two sentence ends or pauses. A change of person has to be worth
  it, so nobody flickers; when no mouth moves enough, nobody in the picture speaks. `follow` cuts the
  main clips where another person speaks or the recording changes its camera (to the frame), aims
  each part at its own face, and shows the whole picture between soft sides where it cannot tell,
  with a review line. Only what the canvas crops is cut like that. The recipes for talking heads,
  podcasts and clips, `change_shape`, and the second shape of the style format `both` use it.
- Several cameras (`change_cameras`): by the microphones when one of them leads for 40% of the talk or
  more, else by the mouths of each camera's own person, else in turns at sentence ends (3 to 20 s). The
  summary says which. While nobody in the pictures speaks, as during a question from behind the
  camera, the one who listens shows. A camera shows only while it was recording
  (`speaker::recorded`), and one that began minutes later is found too (`sync`).
- The recipes look for faces while they transcribe: the two do not need each other.
- `edges::off_shots` takes the last frames of another shot off a cut where the recording changes its
  own camera within 0.4 s of it, unless a word is in them.
- Hooks: an automatic hook must be a complete sentence of at most ten words that makes sense alone
  (`analyze::stands_alone`: no leading conjunction, no pronoun for something unsaid, no answer, and in
  Tagalog a word for who or what it is about), or the question in the first line of an interview. A
  recording in a language other than English and Tagalog gets none. Later in the video only a strong line counts. Otherwise
  none and a review line.
  A short hook holds 3 s.
- A failed `edit` removes the project folders it created and did not finish; finished projects stay.
- Talking heads: punch-in switches prefer cuts and phrase boundaries and fall back to word gaps to
  meet the shot limit, never inside a word.
- Tutorial: only transcript-word-free silence is sped up and muted; a silence cut never passes the
  next word. Speed labels sit top centre, away from the captions.
- Retakes: review and cut cover only the repeated sentence (or one near segment within 12 s), at
  most 16 s; far repeats are review-only, and review text asks to listen before cutting. A line that
  comes back a third time is a refrain and stays.
- Told twice (`analyze/lines.rs`): takes of one answer in other words are found by rows of at least
  three sentences that are alike, in the same order, up to ten minutes apart. One take right after the
  other is sure: "Cut the retakes" and "Make it shorter" (`remove_told_twice`) take the first one out,
  up to the start of the second. A first cut only says so, with both times, since it can be a minute
  of the video. Anything less sure is offered with both times.
- Clips: `analyze::highlights` opens a clip on a whole sentence that needs nothing before it, or on the
  question an answer belongs to, and ends it where the thought ends; a clip holds one topic and a
  story once, and is 20 to 60 s of kept time. With fewer such moments there are fewer clips, and the
  report says so. Each clip starts a breath before its first word and lets the last one ring out. The shared transcript under `projects/.sources/` is keyed by a SHA-256
  of the analysis audio, source duration and transcription settings, including the resolved
  provider. A reused title cannot select another recording's words. Each extracted clip
  places supplied B-roll at sentence starts in its own kept words.
- Beats: tempo prefers the 80 to 160 BPM relative (1x, 2x, 1.5x) of the strongest period and the
  grid never steps onto an offbeat. Montages start each source past its opening and the still card
  it may begin with (`edges::past_card`) and report footage that runs out; promo lines end before the
  next line starts. `recipes/moments.rs` chooses the shots: each file is looked over once in small
  pictures, its shots are spread over all of it, and each is the liveliest stretch of its part that
  nobody saw yet and that has no black frame. Files come in turn, in another order each round, and
  the video ends when none has anything new. "Make the cuts faster" chooses the same way. Shots that lose a lot of their picture are aimed at what
  there is to see (`derive::aims`), and the report says that they are cut off.
- Shape: `recipes::usual_canvas` chooses it for the recipes and for Studio's first screen when
  nobody did. Shorts and clips are 9:16, an explainer follows the style, everything else keeps the
  shape most of its footage has.
- Names: `recipes::video_name` takes the name of the file or the folder unless a camera or an
  archive made it up (`IMG_0130`, long numbers); then, and with several clips, it is the kind and the
  day, "Vlog, Dec 25". A vlog or promo with lines is named after the first one.
- Cut edges: `edges::settle` looks at the picture around each edge and takes cards, dips to black
  and other shots out of the breath. Stretches under 0.3 s without a word go.
- Finding pictures: see [What to search for](#what-to-search-for-recipessubjectsrs-recipesfindingrs).
  Providers try medium/smaller renditions first and skip known over-cap files.
- Rights: `Workspace::add_asset` imports an adjacent `<file>.source.json` into `project.sources`
  (approval reset: it is project-local), so credits and the final-render gate follow fetched files
  into any recipe; Studio and `cutout --world` persist those sources with the assets.
- Explainer: glide starts at 1.06x and keeps focus endpoints inside 80% of the initial pan room, so
  the cover crop never clamps mid-shot. Crops discarding over 30% of a picture are named in review
  with a `fit: contain` patch. Headings attach to the shot where the narration says them (in order);
  unmatched lines go to review. Voice-only edits show one to three large words in Anton, in one
  size, on the moving background of `recipes/scenery.rs`.
  16:9 explainers default captions to 0.8. A sole narration video keeps picture and voice on the
  same source cuts. Every visual is probed before the project is created.

### Documentary modules (done)

Ideas and published measurements come from NextPhase Editor V1 (see CREDITS.md). Its code, text,
design tokens and sounds are not copied: its licence allows making videos but not repackaging, so
everything here is written fresh.

```rust
// render: per-clip grades, all transition kinds on main and overlay clips, overlay alpha, masks
// with outline. Frame order: background → main track → overlay tracks, with gfx.draw_behind
// (mega text) drawn just before the first overlay track holding a masked clip (after all
// overlays when none has one) → cut effects (dip/flash/negative/glitch) → project look →
// gfx.draw (text, captions). So the world sits under the mega word and the cut-out over it.

// graphics
impl Graphics {
    /// Draws only `mega` text items (called between the main track and the overlays).
    pub fn draw_behind(&mut self, project: &Project, t: f64, pixmap: &mut tiny_skia::PixmapMut);
    // `draw` skips mega items.
}

// footage: free, licence-tracked material
pub const VIDEO_CAP: u64 = 150 * 1024 * 1024;   // largest video fetch downloads
pub const IMAGE_CAP: u64 = 40 * 1024 * 1024;    // largest picture
pub enum Provider { Nasa, Commons, Archive, Openverse, Pexels }   // Pexels only with PEXELS_API_KEY
impl Provider { pub const ALL: [Provider; 5]; pub fn as_str(self) -> &'static str; pub fn label(self) -> &'static str;
                pub fn available() -> Vec<Provider>; pub fn parse(name: &str) -> Result<Provider>; }
pub enum MediaKind { Image, Video }
pub struct Candidate { pub id: String /* "nasa:ID" */, pub provider: Provider, pub kind: MediaKind, pub title: String,
                       pub page_url: String, pub thumb_url: String, pub width: u32, pub height: u32, pub duration: f64,
                       pub license: String, pub license_url: Option<String>, pub author: Option<String>,
                       pub flag: bool, pub flag_reason: Option<String> }
pub struct SearchOptions { pub kind: Option<MediaKind>, pub providers: Vec<Provider>, pub per_provider: usize }   // default: available(), 4
pub struct SearchResult { pub candidates: Vec<Candidate>, pub warnings: Vec<String> }
/// Providers in parallel; a failing provider becomes a warning. per_provider is clamped to 1..=20.
pub fn search(query: &str, opts: &SearchOptions) -> Result<SearchResult>;
pub fn contact_sheet(candidates: &[Candidate], out: &Path) -> Result<()>;   // numbered thumbnails
pub struct Fetched { pub path: PathBuf, pub source: Source, pub candidate: Candidate }
/// Into <ws>/footage/<provider>-<id>.<ext> through a .part file, within the caps, ffprobe-checked as the
/// expected kind, with <file>.source.json beside it. An earlier download of the same id is reused.
/// Over https only, redirects included: a provider's http:// address is asked for as https://.
pub fn fetch(ws: &Workspace, id: &str) -> Result<Fetched>;
/// Adds a fetched file to a project as an asset and records its source through ops.
pub fn add_to_project(ws: &Workspace, project: &mut Project, project_dir: &Path, fetched: &Fetched, role: AssetRole) -> Result<String>;
/// Flagged sources nobody approved that the project's clips use.
pub fn blocking_sources(project: &Project) -> Vec<(String, Source)>;
/// Refuses a final render while blocking_sources is not empty (CLI render --final, MCP render, Studio export).
pub fn check_final(project: &Project) -> Result<()>;
pub fn source_op(project: &Project, asset: &str, source: &Source) -> Result<Op>;   // the set op that records a source
pub fn used_assets(project: &Project) -> BTreeSet<&str>;
// rights (crate-private): public domain, PDM, CC0, CC BY, CC BY-SA and the Pexels License pass; NC, ND,
// GFDL alone, fair use/non-free and unknown are flagged. NASA items whose credit names someone else or
// that mention copyright, and Archive items with no licence outside Prelinger, are flagged too.

// sfx: a synthesized sound kit and its placement grammar
/// Music VeeCut plays itself (`beds.rs`), about -18 LUFS. The bars stretch a little so that the last
/// chord falls where it has to and rings out to the end. A long bed is one round of its chords copied:
/// the second round already has the first one ringing in it, so there is no seam.
pub enum Bed { Pads, Plucks, Beat, Arcade, Forest }   // Calm, Gentle, Upbeat; the last two repeat a loop of the kit
pub fn bed(folder: &Path, bed: Bed, seconds: f64) -> Result<PathBuf>;   // 48 kHz stereo WAV of exactly that length
pub fn made_bed(file: &Path) -> Option<Bed>;   // from its name; `derive::beats` knows the beats of such a file and does not listen
pub fn lay_bed(ws: &Workspace, project: &mut Project, dir: &Path, bed: Bed) -> Result<PathBuf>;   // under the whole edit, in its media/ folder
pub enum Sound {
    Click, Tick, PaneClick, Swish, Glitch, Riser, SubTone, SubBoom, Impact, Hit, Outro,
    Chiptune, Coin, Blip, TonalPop, Shimmer, ForestNight, HeartThud, BreathIn, BreathOut, TwigSnap,
    Calm,
}
impl Sound { pub fn role(self) -> &'static str; }
/// `transient` = seconds to the hit (the file's loudest sample); `level` = loudest 50 ms, K-weighted, LUFS scale.
pub struct KitSound { pub name: String, pub sound: Sound, pub path: PathBuf, pub transient: f64, pub duration: f64, pub level: f32 }
pub fn kit_dir(ws: &Workspace) -> PathBuf;   // <ws>/.veecut/sfx/v{KIT_VERSION}/
pub fn kit(ws: &Workspace) -> Result<Vec<KitSound>>;   // 25 deterministic 48 kHz mono WAVs (four clicks and one per other sound); missing files written
pub fn regenerate(ws: &Workspace) -> Result<Vec<KitSound>>;   // writes every file again
// KIT_VERSION = 3 (folder vN), PEAK_DB = -3 dBFS sample peak, LAG = 0.008 s, DEFAULT_VOICE_LUFS = -20.
// The synthesized samples and levels are made once per process (LazyLock), so repeated kit() calls
// only write files that are missing.
pub struct Cue { pub at: f64 /* the picture change it belongs to */, pub sound: Sound }
/// Places cues on the `sfx` audio track (created when missing), one Sfx asset per kit file: each hit
/// lands LAG after its cue (heads before 0 are trimmed, tails stop at the main track's end), clicks
/// closer than a frame merge, the four click variants rotate, and each sound's loudest 50 ms sits a
/// fixed distance under the voice (clicks 4.5 dB, panes 9, swish/glitch/tick 5.5, riser/impact/hit
/// 1.5, outro 8, sub boom 15, sub tone 18, coin 5.5, blip 6, chiptune 18, tonal pop 12,
/// shimmer/forest night 24, heartbeat 15, breaths 16, twig snap 11, calm 20), capped at a -1 dBFS sample peak.
/// Returns the number placed.
pub fn place(ws: &Workspace, project: &mut Project, project_dir: &Path, cues: &[Cue], voice_lufs: Option<f32>) -> Result<usize>;
pub fn loudness(path: &Path, range: Option<(f64, f64)>) -> Result<f32>;   // integrated LUFS (ebur128); under 400 ms reads -70
pub fn bed_volume(voice_lufs: f32, music_lufs: f32, under_lu: f32) -> f32;   // linear trim, never above 1.0
/// Cuts (dB <= -60 is silence) or pulls down a music bed over timeline ranges: splits its clips at
/// the edges, multiplies the middle pieces' volume, 20 ms fades on each side. Atomic through ops.
pub fn shape_bed(project: &mut Project, track: &str, moves: &[(f64, f64, f32)]) -> Result<()>;

// matte: people told from what is behind them
pub fn status() -> String;
pub fn ready() -> bool;   // the model file is present with the pinned size and SHA-256; no network
pub fn get_ready(progress: &mut dyn FnMut(&str), stop: &Stop) -> Result<()>;   // downloads it, with progress
/// Which clips: every main-track video with a face in or around it, those in a range (split at its
/// ends), or these, on any picture track.
pub enum Part<'a> { Whole, Range(f64, f64), Clips(&'a [String]) }
/// Both set `Clip.mask` on the clips themselves and return what `derive` tools return: the changed
/// project for the caller to save as one undo step. `amount` is `Mask.blur`, above 0 to 1. `behind`
/// becomes the canvas backdrop; None leaves the canvas as it is.
pub fn blur_background(job: &mut derive::Job, project: &Project, part: Part, amount: f32) -> Result<derive::Made>;
pub fn remove_background(job: &mut derive::Job, project: &Project, part: Part, behind: Option<Backdrop>) -> Result<derive::Made>;
pub fn restore_background(project: &Project, part: Part) -> Result<derive::Made>;
/// One clip or picture: blurred with `blur` above 0, else gone. A picture gets one look of the network and a
/// PNG mask of at most 2560 pixels (still.rs).
pub fn person(job: &mut derive::Job, project: &Project, item: &str, blur: f32) -> Result<derive::Made>;
/// Huge words between the person of a main clip and what is behind them.
pub fn behind(job: &mut derive::Job, project: &Project, item: &str, at: f64, seconds: f64, words: &str) -> Result<derive::Made>;
/// Seconds it would take now. 0: every mask is there. The first call runs the network once.
pub fn estimate(project: &Project, project_dir: &Path, part: Part) -> Result<Estimate>;
// How a mask is made (masks.rs, motion.rs, filter.rs): the video is worked on in pieces of 16 frames, up
// to eight workers at once, each taking several pieces in a row while there are many. The network looks
// at every 8th frame. For the frames between, blocks of 16 pixels are found again in the frames before
// and after that were looked at, and bring their part of those masks along (`motion::fill`). Where a
// block is found in neither and the two masks differ there, the network looks at the frame halfway,
// at most at every second one. Each mask is then averaged with those of the 4 frames before and after it wherever the picture
// stands still (`agree`), which takes out flicker, and gets the edges of the full picture from a
// fast guided filter (`guide`, `enlarge`). A frame's mask depends only on the frames around it, so
// pieces meet without a seam. They are joined into one FFV1 file, at most 720 pixels on the short
// side, with the person's share of each frame beside it as JSON. A file is found again by the
// video's name, size and date for any part it covers. Pieces of a stopped run are used by the next.
// MODNet ONNX (Xenova/modnet, revision fa2fa546, 25,888,640 bytes, Apache-2.0) downloaded on first use to
// ~/.veecut/models/modnet-fp32-07c308cf.onnx; run by tract at a 384-pixel short edge; masks cached in
// <project>/.cache/masks/. The cut-out goes on an overlay track named "Cut-out", above B-roll.
pub struct CutoutReport { pub mask_asset: String, pub overlay_item: String, pub frames: usize, pub seconds_taken: f64 }
/// Masks the main-track clip at timeline [from, to) and places an overlay copy of it with the mask.
pub fn cutout(ws: &Workspace, project: &mut Project, project_dir: &Path, from: f64, to: f64, outline: f32,
              progress: &mut dyn FnMut(&str)) -> Result<CutoutReport>;

// qa: words check
pub struct WordIssue { pub at: f64, pub expected: String, pub heard: Option<String>, pub missing: bool,
                       pub near_cut: bool, pub near_sound: Option<String>,
                       pub cut: bool, pub said: Option<HeardWord> }
pub struct WordsReport { pub expected: usize, pub matched: usize, pub missing: usize, pub changed: usize,
                         pub issues: Vec<WordIssue>, pub provider: String, pub verdict: String }
/// Expected = words of transcript.json and transcript-*.json placed on the timeline (the caption
/// mapping). Tokens are normalized (case, punctuation, digits spelled out, "every one" = "everyone")
/// and aligned by edit distance with a time-proximity cost inside a ±10 s band. `near_cut`: a
/// main-track cut within 0.25 s of the word; `near_sound`: a clip on an audible audio track (not a
/// transcribed voice) starting within 0.15 s; `cut`: a part of the word is outside its clip, the clip
/// ends in the sound right beside it, or nothing sounds where it should. A first cut names only missing
/// words that are cut or under a sound: any other one the transcriber missed. The CLI and MCP use local whisper unless the
/// config's provider is `groq`.
pub fn check_words(project: &Project, project_dir: &Path, render: &Path, opts: &TranscribeOptions,
                   progress: &mut dyn FnMut(&str)) -> Result<WordsReport>;
```

Workspace additions: `footage/` (`Workspace::footage()`, downloaded found material, never edited after
download), `.veecut/find/` (`last.json` and the contact sheet `last.png` of the last search),
`.veecut/sfx/v3/` (the generated kit). `veecut init` adds `footage/` and `.veecut/find/` to `.gitignore`
and a commented `PEXELS_API_KEY=` line to the `.env` template. New workspaces also ignore
`projects/*/media/` and `.veecut/beats/`.

#### The documentary recipe (`recipes/documentary.rs`)

Defaults to 16:9. Cuts pauses and mistakes like the talking-head recipes and crops to the face, then
plans beats on word onsets: runs of about 4 s of pictures (0.6 to 1.5 s each, aim 0.95; past 180 s the
body after the first 10 s uses 1.2 to 2.0, aim 1.6) between face beats of 1.2 to 2.5 s (aim 1.8). It
opens on pictures and never places two face beats in a row; without material the face stays on screen.
`--broll` files come first; `find` looks for what each other run names (see below), prefers video and
takes at most 2 files per run. A found file is only shown in its own run, one still for as long as
the run needs it. A run without one belongs to the speaker, or in a script to the moving background.
A script whose pictures are all looked for has a run for each thing it names (`named_beats`).
A photo that is nearly black keeps its own colors and gets its shadows opened (`lit_grade`).
Video pictures start at `past_opening` (max of 10 % and min(10 s, 25 %)) and `lit_start` steps
past starts whose middle frame is 95 % under 10 % luma. Each picture is an overlay clip on `broll`, muted, with a
`grade` chosen from the line's words (warm, mono, cold, teal) or an eight-step rotation (natural 3, teal 2,
mono 2, warm 1), halftone 0.22 on non-mono stills, vignette 0.35 natural or 0.25, and a Ken Burns push of
5.5 % per second capped at 1.2x. Transitions: none for a picture at 0:00, because the first frame is the
cover wherever the video is shown, tiles (9 frames) on the first picture otherwise and every third run,
negative (4) into a line after a 1 s pause, focus (9) at other run starts, glitch (4) on words like
"broke" or "leaked", whip (4) out of a shot of 1.2 s or more at most every 20 s, flash (1) on every third
cut inside a run. Captions switch to `reveal` (Inter, 0.057 of the height in 16:9, `ink_on_light`) unless
off. Display words: one `keyword` (1.2 s) per run on a stressed word, `shock` (0.8 s) for numbers and
money within round(1.5 per minute), `black_card` for "nothing", "nobody", "none", "wala" or "no one" (at
most 2); never on a face beat, never overlapping, and keywords and shocks only on `display_worthy`
words (an amount, an acronym or a concrete word of 5+ letters). When `matte::ready()`, `mega` words go
behind a cut-out on face beats of 1.2 s or more holding such a word where `face_through` finds the face
at nearly every check, floor(length / 45 s) of them, at least 1;
otherwise review gives the `veecut cutout` command. Cues: click per picture change and face beat, nine
pane clicks per tile reveal, glitch, swish on whip, tick per display word, sub tone per black card,
impact where the bed returns; none with a `voice_only` style. The bed (`--music`, a file or a name of VeeCut's, else the first file in
`my-sounds/music`) runs from 0 at `bed_volume(voice, music, 5.5)` (0.35 when unmeasured), fade in
0.03 s, out 0.9 s; `shape_bed` silences it from 0.05 s before the punchline (the last sentence of at
most 12 words starting after 40 % of the length, not a call to action) to 0.02 s before the next line,
and pulls it 8 dB under black cards.

#### Studio additions

Stock (`footage_panel.rs`): one `footage::search` worker and at most 3 thumbnail downloads,
answers tagged by search generation. Results are kit cards with the licence in one word ("Free",
"Credit", or "Check" for a flag or a no-commercial, no-derivatives or unknown licence); hovering
gives all of it. The plus fetches to the playhead and the card's menu to the files; a result whose
page is already among the project's sources says "Added". Sources are chips behind the filter icon,
and without a key the Pexels chip opens its card in Connections; Pexels turns on without a restart.
Only a search that found nothing says which sources did not answer, with the raw errors on hover.
When every asked source fails, the empty result says so instead of suggesting other words. Fetching runs on a background thread and
merges only `assets`, `sources` and `tracks` through the undo path, refusing if those changed
meanwhile. Credits (`browse/media/credits.rs`), a part that shows once the project has a source,
with a count while one is flagged: every found file with a tick or a warning, Approve and
Flag through `set` ops on `/sources/<asset>/...`, and the credits with Copy. Final-quality
export lists `blocking_sources` with Approve buttons and calls `check_final`. Inspector: Grade
(look, halftone, vignette, recolor), Mask (outline, remove), all transition kinds with per-kind
default lengths (crossfade and dip 0.5 s, flash 1 frame, negative, glitch and whip 4, tiles and
focus 9, capped at the clip), "Cut out the speaker" on a selected main-track video clip, the
documentary text presets, the Reveal caption mode and Ink on light. New edit with the Documentary
kind takes B-roll files and a find switch. Capture hook: `VEECUT_STUDIO_TAB=media|sources|footage`
saves only `00-paused.png` of that tab and quits; `VEECUT_STUDIO_SELECT` selects an item id,
`VEECUT_STUDIO_AT` seeks (seconds), `VEECUT_STUDIO_QUERY` is the Stock search (default `moon`) and
the capture waits for its thumbnails.

Generate (`generate_panel.rs`, workers in `services.rs`) uses the engine's Higgsfield CLI adapter.
Until `[higgsfield] connected` is true it shows two lines and Connect Higgsfield, and starts
nothing. After that, readiness runs only when its Media sub-tab or Connections opens or regains
focus. Missing CLI, signed out, missing billing workspace, connected and failed checks each have a
visible next step, on the tab and on the card. Browser sign-in runs with piped output, retaining
only a local HTML fallback and redacted errors; Cancel kills the child. VeeCut never reads
Higgsfield's password, token or credentials file. Sign out requires confirmation.

The form (`generate_form.rs`) uses `prepare_job` for shared model defaults and canvas shape; a shape
chosen in the form goes along as `aspect_ratio`. Each input edit clears the quote and advances its
revision, so a late price reply cannot authorize different inputs. One button stays in sight under the
form: it asks for the price, then says it ("Make it, 4 credits"), and only that second press makes
something. It uses only the accepted quote; the engine quotes again and enforces spending limits, which
are behind the gear and save to `[higgsfield]` in `config.toml` when it closes. A start picture is this
frame, a picture of the project, a file, or one dropped on the form (`Plan::StartFrom` in `drops.rs`).
This frame uses the Rust compositor on a worker, writing a unique PNG in the project's `.cache`; checking
a price uploads a selected start image. Stop ends local waiting while the persisted job remains resumable
under Recent, whose cards share the Styles worker for their pictures. Completed paths enter the
existing import worker and ops/undo path, never replacing edits made during generation. A result
for another project stays in workspace history. Files shows its provenance badge and prompt,
and Export counts generated timeline clips with a platform-label reminder.

`VEECUT_STUDIO_TAB=generate` captures this tab, `song` and `sound` the forms of Audio.
`VEECUT_STUDIO_HIGGSFIELD=connection|quote|finished`, which needs `[higgsfield] connected = true` in
the capture's `config.toml`, selects a readiness check, a prompt-only quote, or resuming the newest
recorded job. The quote prompt comes from `VEECUT_STUDIO_QUERY`. These hooks never create a job or
start sign-in; fixture states and finished jobs use `VEECUT_HIGGSFIELD` with a fake CLI. Captures
wait for the check, quote or import before saving. Imported Higgsfield results switch to Files,
select and reveal their card, and name the added file and provider in a message.

### Studio Media and Looks tabs

`browse/media.rs` is the list of files: only cards in sight are built, at most 48 previews are
kept, and `queue_waveforms` reads strips and waveforms only for files on the timeline, so a
project of several hundred files scrolls without its memory growing (`cargo test -p veecut-studio
--lib scrolling_three_hundred -- --ignored --exact` run as the test binary with `VEECUT_HOME` set
measures it). The one video under the pointer gets a `strip::strip` of 24 pictures to run through.
`browse/media/files.rs` does what a card's menu asks: find or replace (`relink_op`), rename (a
hard link with the new name beside the old file, so undo and other projects still find it), show in
folder, delete (the asset with its clips and any filter, mask or backdrop that used it, one step),
import a folder and add a `.cube` file. These run on a worker, one at a time, and are dropped if
another project was opened meanwhile. A sound is a tile with its waveform, a video the picture a third
into it, around the face when `project.faces` knows one. `own_business` leaves out what is VeeCut's
own, and `audio::sound_name` gives the kit's sounds and loops the names they have in Audio.

An edit with nothing in it (`duration() <= 0`) shows `welcome/empty.rs` in place of the picture. What is
dropped or imported there goes through `Studio::add_first` onto the main track in order
(`Place::InOrder`), as one undo step; the right card has only the shape until then.

Looks has Filters, Styles and Adjust. `browse/looks.rs` draws the filter cards: one frame of the edit, without the filter being chosen,
text or captions, is rendered at 240 px off the UI thread and graded once per color file and
built-in look with `render::filter_rgba`; the last card imports a `.cube` file. It is drawn again when the edit or the playhead moves, not
during playback. "This clip" means the selected clip, or else the main clip under the playhead.

### Studio Audio and Captions tabs

`browse/audio.rs` has the four parts of Audio, each in a file of its own under `browse/audio/`.

- Whatever has to be fetched or made goes through `Studio::make`: a closure that changes a copy of the
  project on a worker, with a strip that shows how far it is and a Stop. The result is one `Set "/"`,
  so one undo step. When somebody went on editing meanwhile, the closure runs again on the edit as it
  is; what took long is cached by then.
- `player.rs` is the one player for songs, sounds, voices and takes. ffmpeg decodes, rodio plays.
  Another sound or the edit's own playback stops it, and tests and captures hear nothing.
- `voice.rs` keeps nothing of a voice but what is typed and chosen. `speak::Sample` says hello before
  any download: 20 short Ogg files in the engine, or the person's own recording.
- `maker.rs` is the form for a song or a sound of Higgsfield, in place of the list while it is open. A price belongs
  to exactly the words and settings it was asked for. The work goes through `Studio::make`, which may run its
  closure twice, so the finished file is kept beside the closure and never paid twice. Jobs of the project
  that are not in it, because VeeCut was closed or stopped, stand at the end of the list (`Maker::left`).
- `record.rs` counts, starts the picture and the microphone together, and lists takes. `mic.rs` holds
  the open microphone; its `Drop` saves what it heard. A take is a file `media/voice-over-N.wav` from
  its first second on, shown as long as the project does not use it, so undo makes a kept one a take
  again and `record::recover` finds one that was cut off. `VEECUT_STUDIO_MIC` puts a WAV in place of
  the microphone (`Recording::of_file`); tests and captures never open a real one.

`browse/captions.rs` has Styles, Words and Lines.

- `styles.rs` draws the looks of `actions::caption_looks` with the engine, over the edit's own frame
  and with the words at the playhead. Each card is a sheet of its states, played while the cards are
  new or under the pointer. `actions::restyle_captions` groups the words anew for the look and, when
  its letters are in the way of a head, weighs the other places and two smaller sizes
  (`off_the_heads`). Captions that look like none of the cards get one of their own, "Yours", which
  stays until the project closes. All looks but Subtitle have an outline of at least 0.08 or no
  outline and dark ink on light.
- `words.rs` shows `actions::spoken`: the transcripts through the time map of the edit, and its pauses
  (`actions::measure` finds the real ones in the sound). It is read on a worker for each state of the
  project, and a cut waits until the words on screen are of the edit as it is. Only rows in sight are
  drawn. `actions::cut` and `fix_word` do the work.
- `lines.rs` edits pages through `captions::replacement_ops`. Words that stay keep their times; new
  ones share the time of those they replace.
- `files.rs` saves and imports subtitles. Translating is a request in the prompt box: the agent sends
  the lines back through `captions` with `import`.

### Studio shell and the first edit

`app.rs` holds the `Studio` struct, `new`, `poll`, the clipboard and the frame loop. Each cluster of
`impl Studio` is a child module declared with `#[path]`, and the state of a part is a struct in that
part's own file. The window is four cards: `browse/` (left: `media`, `audio`, `text`, `captions`,
`effects`, `transitions`, `looks`, `stickers`, one file a tab), `preview.rs` with `picture.rs` and the
prompt box `ask.rs` with `ask/` (middle),
`side_panel.rs` with `inspector/` (right) and `tools.rs` with `timeline.rs` and `timeline/` (bottom). `bars.rs` is
the top bar with its menus and `toasts.rs` the messages over the picture. The rest are
`welcome/` (the start screen: `mod.rs` with its state, `give.rs` the box, `files.rs` and `words.rs`
what is given and typed, `choose.rs` the kind that suits it, `kinds.rs` the ten kinds, `pictures.rs`
the price of Higgsfield pictures, `run.rs` the first cut, `projects.rs`, `empty.rs` an edit with
nothing in it), `shapes.rs` (what people call the shapes of a video), `guide.rs` (First steps),
`document.rs` (the open project, undo, save and reload), `export.rs`, `note_flow.rs` (what becomes of
a request), `compare.rs`, `drops.rs`, `shortcuts.rs`, `documentary.rs`, `footage_panel.rs`,
`closing.rs` (quitting and unsaved edits; `unfinished` names every kind of work that ends with the
window, and Quit in the menu of a Mac closes the window, `quit.rs`), `versions.rs`, `listening.rs` (Add captions),
`caption_review.rs` (Listen again), `handoff.rs`, `capture.rs` (pictures for documentation) and
`flow.rs`.
`services.rs` holds what runs outside the edit (`Services`: agents, skills, Generate) with
`agent_panel.rs`, `connections.rs`, `styles_panel.rs`, `skills_window.rs` and `save_look.rs` as its own
children.

- **Look.** `brand.rs` shows the logo; its SVGs are in `assets/brand/`, and `scripts/brand.py` makes the
  app icon and the pictures from them. `theme.rs` has the colours, type and spacing, `icons.rs` the
  Phosphor icons as two small fonts that `scripts/icons.py` makes, and `kit.rs` every part a panel is built from: tools, rows,
  cards, menus, dialogs, messages. A panel uses these and egui's own widgets, never its own fill or
  outline. Every control has a name for screen readers, also when only an icon shows, and tests find
  it by that name (`testing.rs`). `cargo run -p veecut-studio --example kit` draws all of it.
  Grids (`kit::cells`) build only the cards in sight, plus the row before and after them while the
  keyboard is in use, and `kit::follow_focus` scrolls to what Tab reaches.
- **Commands.** `shortcuts::Command` is the one list of what a key does. The toolbar (`tools.rs`), the
  menus, the tooltips and the sheet of shortcuts read their keys from it. While a dialog of any kind is on
  screen (egui's top modal layer) the keys are its own. `shortcuts::group` says where
  a command stands in the sheet; a new one is under Edit until it is named there.
- **Inspector.** `inspector/mod.rs` picks the tabs and the form for what is selected; each form edits
  a clone of its value, and the difference becomes one `Op::Patch`. `fields.rs` has its rows and
  keeps a drag or a typed value as a draft until it ends, so that it is one undo step; the picture
  shows the draft meanwhile (`inspector::draft`). Drawing a form never changes a value. For several
  items of one kind the form is that of the first, and its ops are repeated for the others without
  what is their own (`for_another`). What a form cannot do itself, such as choosing a file, it
  leaves in `Inspector::wish`, which `side_panel.rs` grants.
- **Place.** `inspector/place.rs` says where an item stands (`Scene::place`) and what moving, scaling
  and turning it changes (`Scene::changed`): a title's position and size, a frame, or a pose, and
  with keyframes always the one at the playhead. The sliders, the handles on the picture and the
  arrow keys all go through it.
- **Cards.** `inspector/pictures.rs` draws the small pictures on the cards on a thread of its own,
  each once, with the engine's `render::Gallery` and text renderer. They show the part of the footage
  with the person in it (`crop::subject`): a detected face, else what the clip is framed around.
- **Canvas.** Footage that fills the video hides what is behind it, so choosing a background shows the
  clip, or without a selection every main clip, whole, and **None** fills the video again. With only
  footage in the shape of the video there is nothing to choose.
- **Clip tools.** `clip_tools.rs` runs what makes a file (freeze, reverse, curves, steady, cut out)
  one at a time off the UI thread, with its progress and Stop over the picture. When somebody went
  on editing meanwhile, it runs once more on the new edit, which finds the file there.
- **Galleries.** `browse/thing.rs` is what the tabs Text, Effects and Stickers share: a `Thing`, its card,
  and the three ways it gets on the video (`put` at the playhead, `carry` to the timeline as a
  `timeline::Dragged`, `drop_on_picture`). `Fresh` remembers what a click added last: another text or
  effect chosen right after takes its place as long as nobody touched it, the plus always adds, and the
  next one starts where the playhead was before it moved on to show the last. A text card that would
  stand in the middle begins to look for its place where a hook stands when somebody talks there
  (`looking`), since the middle is their chin. Transitions work on
  `current_cut`: the cut selected on the timeline until the playhead goes elsewhere, else the nearest.
- **Moving cards.** `previews.rs` draws them on one worker, through `render::Gallery`, only while they are in
  sight. A card at rest is one frame; under the pointer it gets all its frames, on a frame of the
  person's own clip for effects and transitions. What never changes is kept as PNG under
  `cache/cards/<version>-<time of the program>`, and another build removes it. The textures have a
  budget of 24 MB beyond what is in sight.
- **Quitting.** Every way out saves, including Quit in the menu or the Dock, which reach only
  `on_exit`, and an inspector field still being typed. Closing the window asks first, in one
  question, while an export, a first cut, Add captions or an agent runs. Captures and the scripted
  first edit are never asked.
- **Versions.** The menu of the project's name opens it: the project's `.history` snapshots as cards,
  newest first, each named after the most noticeable thing its save changed (`changes::between` with the
  one before). A worker draws each where that change is once its card is in sight, and ends with the
  window. Going back is one undo step. Undo itself stops at this session's edits.
  A first cut's first snapshots are an empty project and a half-built one.
- **When it breaks.** `diagnostics.rs` writes each panic to `~/.veecut/logs`: `crash-` for the
  window, `worker-` for a thread. The next start mentions a crash once. Report a problem
  in the help menu copies the details and opens the page for them: version, system, ffmpeg path, connected agents by name, last error and newest
  log, with the home folder shortened to `~`. Nothing is sent. The newest five logs of each kind stay.

- **Connections** (`connections.rs`). A modal with one row for each agent and service, opened from
  Settings, the agent's chip, the prompt box, First steps, Generate, Stock's Sources, New edit's
  picture row and the welcome screen. Nothing is chosen, checked or started for the person, and no warning colour
  shows, until they connect something. A row says whose account it uses, and one line over them what
  leaves the computer. The order is the same for everybody; what few people have waits under More. The
  squares hold letters, since the makers of these agents ask for permission before their logos are used. Connect opens the terms:
  what it gets, what it may do, what it costs. Only the button under them checks an agent
  (`agent::detect` for that one), asks Higgsfield, or asks a key's service
  (`footage::check_pexels_key`, `transcribe::check_groq_key`). `config.toml` or `.env` is written
  once that passes. Otherwise the card names the problem and its way out: the install command to
  copy (VeeCut never runs installers), Sign in, a model picker, or the engine's own fix, each with
  Check again for that card alone. Cancel and Disconnect forget what was asked and leave the agent's
  own sign-in alone. What a connected card can do besides is in its menu: Check again, Sign in, Use in
  any folder, Disconnect. "Use in any folder" reads the agent's user settings when it is chosen, shows the file and the exact entry, and adds or removes it
  with the agent's own command (`agent::Everywhere`) on a worker. It offers Copy where the agent has
  no such command and leaves an entry that is not VeeCut's alone. Connecting or disconnecting Groq
  sets `[transcribe] provider` back to `auto`, so speech follows the key again.
  `VEECUT_STUDIO_DIALOG=connections` captures the window, over a project or, with
  `VEECUT_STUDIO_NEW_KIND`, the welcome screen, and `VEECUT_STUDIO_CONNECT=<name>` the terms on one
  card; neither connects anything.
- **Top bar.** One 46-point row: home, the name with its menu (it gives way first), the saved sign,
  then what waits for a look, help, settings, the connected agent and Export. `bars::tests` and
  `tools::fits` keep every row whole in a 960-point window at Large text.
- **Project cards** show one frame, a tall one whole over itself blurred (`projects::on_card`), the length, the name and the day of the last change, with a
  search from nine projects on. The menu (the dots, or a right-click) has Show in folder, Rename (a
  `/name` set through `edit_project`, so it is one undo step in that project), Duplicate
  (`copy_project`, the copy is marked New), Copy for older editors when `style_parts` has entries,
  and Delete, which asks and then moves the folder to the system's Trash (`trash` crate). It is
  pinned to 5.4.2, which its author calls the final release. It has no known hole, does one small
  thing that a person asked for, and a folder of VeeCut's own would be a second bin nobody empties.
  Replace it when a system changes its Trash or an advisory names it.
- **Start screen.** One box, "What are you making?". `files.rs` reads what is dropped or chosen on a
  worker: folders one level deep, streams and length of each file, a picture of it; a text file
  becomes the words. Files are used where they are. Recent recordings lists `inbox/`, newest first, and reads the picture
  and length of the ones in sight. `words.rs` tells a
  wish ("gawan mo ako ng vlog") from a script, by its verbs and length, in English and Filipino.
  `Start::means` decides what the words are for a kind: a script, the lines of a promo, lyrics, or a
  wish. `Start::kind_now` is the kind somebody chose, else the one the words name, else the one that
  suits the files. Tiles in the box ask for what is missing (`Start::needs`), and Make a first cut
  waits for them. What this computer lacks (ffmpeg from `media`, speech to text from
  `transcribe::status`) is one line with one button, only when the video needs it. Downloads, uploads
  and searches are said in the box before anything starts. A voice that is not here yet comes back
  as `NeedsDownload`, and a dialog asks with its size. The voice of a script is a tile beside
  its pictures; its list plays each voice (`speak::Sample`) as it is chosen. A voice of a service says
  "may cost" there, and a line in the box says who gets the script.
  The music of a vlog or a promo is a tile too (`Start::song`): a song in the box, one of `my-sounds/music`,
  or one VeeCut makes (`sfx::Bed`), which a wish names ("na may chill music", `words.rs` `MOODS`) and the list
  under the tile plays and changes. It goes into `EditRequest::bed`.
- **First cut.** The box shows a picture of the recording, one plain step (`run::plain`), how far the
  latest `NN%` or `N of M` line is, the time, and Stop. Stop sets the `generate::Stop` that
  `edit_until` reads; everything in the box stays, so it can start again. A stopped run deletes
  project folders it created and did not finish. When it is done the editor opens and the row over
  the prompt box says what came out and how much there is to check. The rest of a wish ("make it
  funny") is put in the prompt box and not sent. Start empty, or Edit by hand with files in the box,
  opens the editor with the files on the timeline, uncut.
  Its summary and review
  lines are stored in the draft as unpinned markers (`Auto-edit summary: `, `Auto-edit
  review: ` at -1). `recipes::edit` writes them (`recipes::save_edit_receipt`, through
  `edit_project`) on success, so drafts made by the CLI, MCP or an agent carry them too; a second
  call skips lines already stored. They are part of the draft, not an undo step. A note about words
  that may be cut off keeps them in `words`: `recipes::retime` puts its times right after every edit
  and takes it away with the last of them. A run that makes several projects leaves with each only its
  own lines, and returns to the list with them marked New, scrolled to and counted ("3 clips are
  ready"). Projects saved together with numbered names stand by their numbers.
- **First steps.** A popover of the help button with six steps (add a recording, first cut, play the
  draft, review, ask for a change, export). `guide::done` derives each from what Studio already
  knows; Review counts only after the draft has played three seconds. The next step has its button.
  It is a card of its own over the lower left and opens by itself for a project whose first cut was just made
  while `[studio] guide` is on, which its cross turns off. All six show only under the last file of the
  Media tab, else the next one alone, and the card is never wider than the left one. Reaching the end of a short audition does
  not count as watching the whole edit. Progress belongs to the open project, not the previous one.
  Any undoable change completes the Ask step, and no step needs an agent.
- **Prompt box.** `ask.rs`, under the picture. At rest one line; focused it grows upward over the
  picture and the player's controls give way. Enter sends, Shift+Enter starts a line, Escape or a
  click elsewhere closes it and keeps the draft. `open_ask` is the one way in for Cmd/Ctrl+K, a
  selection, a circled spot and First steps, and `attach` for a thing to point at.
  - `ask/mind.rs` owns one worker thread. It measures the edit once per revision
    (`actions::measure`), then answers with next steps (`suggest`) and with what the typed words
    mean (`understand`). Only the newest question waits. Names of things ("clip 1") become words the
    engine knows before it reads them. Words that fit nothing get the closest it has (`Near`).
  - Enter waits for that answer, then `note_flow::decide` picks the way: every part understood and
    no marked section goes to `actions::run_all`, and `Says::Which` asks first when the words mean
    more than one place (`actions::places`). What a button of the window does (`ask/orders.rs`: undo,
    export, split) is done as the button does it, also at the end of a request ("cut the pauses and
    export it"). Anything else goes to the connected agent. Without one, a thing that has to be
    picked opens its tab, "make it better" gets the three best next steps, and the rest gets the part
    VeeCut can do, or the closest edits as buttons with "Connect an agent" after them. Nothing is
    asked of an agent, and nothing is downloaded, without that Enter or a yes in the row.
  - `ask/list.rs` is the list over the field: the closest edits when nothing fits, next steps, all
    actions after "/", what to point at after "@", and the grey words Tab takes. It lies over the
    picture and has two to four rows, so that more than half of the picture stays in sight. The
    examples for an agent only fill the field. A test holds them to requests `understand` does not
    match.
  - Nothing is refused before Enter: while somebody types, the list has the closest. Words that led
    nowhere stay in the box, and those VeeCut could not do come back to it.
  - `ask/row.rs` is the row above the field: the run with Stop, then `Says` (a result, a failure or
    a question) until it is closed or something else is sent. A result names every part of the request;
    a failure repeats the agent's own last line (`AgentTranscript::last_words`). `ask/history.rs` is the drawer.
  - `ask/voice.rs` records a WAV in a folder only this account can open, reads it with `transcribe::transcribe_if_ready` and types the
    words. It never sends them.
- **Messages.** `toasts.rs` draws them in the middle of the tool row, between the tools and Record,
  where they cover nothing. Below 380 points of room, as in the smallest window, they hang under the
  tools, over the times. Never over the picture, except in full screen, which has no tools; over a
  dialog and on the first screen they are in the lower left of the window. The newest stands alone:
  one that needs nothing goes after six seconds, then the error or the missing file before it is
  back. An error stays until it is closed. `plain` takes out what the engine says to programmers
  (which op, where in the file, ids of items), and Copy has all of it. Every message goes through it,
  so do the errors of Export. An op that is refused says `That does not work on this text.` A
  `NothingToDo` is an answer and no error (`Studio::refused`).
- **Missing media.** When an asset's file is gone, a message names it and
  offers Look in a folder (and Choose when only one is missing); matches found are
  relinked as one undo step and their waveforms read again. The check reruns every two seconds,
  so media moved or restored outside Studio shows up; a file that comes back is drawn and its
  waveform read. Waveform and playback errors for a missing file are not repeated as errors,
  and the preview says "No preview while media is missing." `VEECUT_STUDIO_RELINK=<folder>`
  runs Look in a folder for a capture.
- **Timeline and inspector.** A main clip is labelled with the first caption words under it;
  the file name is in the tooltip, and `*emphasis*` marks are stripped from labels. The clock
  takes hundredths; leaving it without typing does not move the playhead. A narrow player hides the
  shape menu, then Point; both are elsewhere too. The topmost layer is the topmost row, and a track
  with nothing on it takes no room. Fit follows the window and text size until a manual zoom.
  Pinch and Cmd/Ctrl+wheel (egui's `zoom_delta`, so lines and pixels count alike) zoom around the
  pointer; the zoom keys, buttons and Fit ease around the playhead, or the middle of the view
  when it is out of sight. A seek that lands out of view pans there, playback turns the page
  until someone scrolls away, and a drag within 32 points of a side edge scrolls. Ruler marks
  always meet whole seconds: a frame step divides the frame rate. A dragged item names what
  letting go does ("0:02.84 (-0.52 s)", "Starts at 0:04.25", "Clip 3 of 5") and draws a line
  across every track where an edge snapped. Escape cancels the drag before it does anything else.
- **Widgets.** `theme::Widgets` is egui's style provider for buttons (eframe's `experimental`
  feature makes that API public): hover, press, chosen and keyboard focus look different, and small
  buttons are at least 24 points tall. A `.fill()` on a button would override those states.
- **How an edit lands.** `landing.rs` compares the edit before and after a change. Items glide
  by timeline time from where they were drawn to where they are, so a cut closes from where the
  footage was; clicks always go by where they are. An edit made here takes `STANDARD`; one from
  an agent or another program (`reload_external`) takes `LARGE` and leaves marks: a green bar on
  what it changed and a tick with the seconds where it took time out of the main track. Items
  that only moved along with a cut are not marked, and clips that overlap in a crossfade are not
  taken for clips that changed places. A request VeeCut does itself lands the same way.
  The marks stay until the next edit made here, an undo or a new request. The playhead keeps the
  moment of the footage it was on, and playback goes on from there.
- **What changed.** `changes.rs` reads two projects and the saved words and says the difference as
  a person would ("14 pauses cut, 21 seconds shorter"), with the times to look at. The prompt box,
  its history and Compare use it for built-in requests, agents and other programs alike. Nothing an
  agent claims goes into it. A new shape lays captions and clips out again; that is not listed.
- **Motion.** `theme.rs` holds the durations (`MICRO` 80 ms, `STANDARD` 160 ms, `LARGE` 320 ms)
  and one curve.
  `motion.rs` reads the system's reduce-motion setting at launch and when the window comes back
  to the front: `NSWorkspace` on macOS, `SPI_GETCLIENTAREAANIMATION` on Windows, and on Linux the
  desktop portal's `reduced-motion` or GNOME's `enable-animations`. `theme::set_motion` turns it
  into `animation_time = 0`, which egui's own fades follow, and every move then jumps to where it
  ends. Captures always run that way. Reduce motion in Settings overrides the system.
- **Redraws.** Idle, the window draws twice a second, the rate at which it looks for edits made
  outside Studio; a worker calls `crate::wake` after sending it something. Jobs without that
  (`Studio::working`) are polled ten times a second, which is also how fast `theme::busy` steps.
  Use it instead of egui's spinner, which redraws the window at the display's rate.
- **Viewer and items.** Expand preview (F) hides the panels and timeline and raises the paused preview limit to
  1280 pixels. Paused frames use physical display pixels up to that limit (640 in the editor);
  playback and speech auditions keep the logical size. While the playhead moves (`move_preview`:
  scrubs, seeks, held arrow keys) one still is drawn at a time and the next one waits for it
  with the newest time (`Playback::still_due`); an edit (`invalidate_preview`) cancels the
  picture being drawn. When the first exact still of a drag takes over 120 ms, the rest of the
  drag shows `render_draft_frame` pictures and the exact frame follows on release. Trimming an
  edge shows the first frame it would keep on the left, or the last on the right, from a
  trimmed copy of the edit. The tests that need `VEECUT_PLAY_PROJECT` share that one project, so
  run them with `--test-threads=1`, a temporary `VEECUT_HOME` and a fresh copy of the project
  (`preview_first_play_benchmark` wants an empty sound cache). `scrub_picture_rate` counts
  the pictures a three-second drag shows: 47 per second on the 720p sample and 9 on 45 Mbit/s
  4K HEVC on an M6 MacBook, against none before. Timeline edit shortcuts stay off until
  the user returns (F or Escape).
  Safe area (G) is a session-only overlay. Both viewers map `graphics::safe_area` to the
  fitted picture, outside the renderer and note hit testing. `VEECUT_STUDIO_SAFE_AREA=1`
  turns it on for captures.
  Circling a spot returns to the editor with the prompt box open. `VEECUT_STUDIO_TAB=preview`
  captures the expanded view. Clicking a caption block (without dragging) moves the playhead into it. A
  caption is one text line, with word timings under a closed Word timing fold. Caption size is
  a basic control; loudness and peak numbers sit under Advanced. Video kind says it does not re-cut the video. The picture's proportions are
  Shape; width, height and frame rate are under Advanced. Clip Fit is at the top of the clip
  inspector. Review rows offer Play this part for a time inside the edit and Play from start
  otherwise. Source times are never treated as timeline positions. Dismiss is undoable.
  Shortcut names follow the platform. S, Q, W and the
  Split button share `timeline::cut_ops`: they cut the selected items under the playhead, or with
  none of those, the main clip there, and never the titles, captions and music over it. Q and W
  are one `trim` each; on the main track the engine moves every other track, and Q seeks to the
  cut. Delete takes other tracks before the main track, whose ripple can remove them. D selects the
  clip under the playhead. With an
  item selected, its controls come first and the receipt of the first cut follows folded; with nothing
  selected the receipt is open above the project settings. With several items selected it shows
  only their number and Duplicate, Delete and Ask. Pressing one of them keeps the group;
  letting go leaves that one selected.
- **Tools and menus.** `tools.rs` has one list of every tool with its `Command`, icon and name, and
  the toolbar, More and the right-click menus are lists of commands, so they use the same words.
  `Studio::fits` says what a tool can work on and `run_tool` does it, whether a key, a button or a menu
  asked. What the window has no room for moves into More. Freeze, Reverse, Stabilize, the curves, Separate
  sound and Follow the subject go through `use_tool` (`clip_tools.rs`), off the UI thread, and so does
  Replace in the menu of a clip. Speed opens the Speed tab of the inspector. `edit::with_room` moves a
  layer that gets slower to a track that has room for it, and a title that gets an effect to an overlay
  track, where text with effects is drawn.
- **The main video always shows.** It gets lower where a row over it would have no room, and
  `Rows::hold_main` keeps its row at the foot of what is seen while
  the rows over it scroll, and at the top while the sounds do. The others go on behind it:
  `Rows::open` says where a row is not covered, and drawing, clicks and boxes all ask that.
- **What is new is seen.** `Timeline::reveal_items` glides to the row and time of a selection that was
  not made on the timeline, such as a click on the picture or something just added, and to the row of
  what a request or an agent laid over the video.
  Rows with only effects, stickers, shapes and labels are 34 points high. The timeline's card gets 30 to
  38 % of the room (`Studio::timeline_card`), worked out again when the room changes, which the text
  size does after the first frame, until somebody drags its edge. The player keeps 270 points of
  width however wide the cards beside it are dragged (`PanelSize::beside_player`).
- **Gestures.** `timeline/hand.rs` holds one `Gesture` (a move, an edge, a fade or a volume), and there
  can be a `Boxing` or a `Stretch` of a transition instead. Until the pointer is let go they only draw;
  then they become ops, one undo step, and `cancel_drag` forgets them. `timeline/edit.rs` has what each
  tool and gesture does to a project, as functions from a project and a selection to ops, so they are
  tested without a window. The harder ones work on a copy and return `derive::changes`. Main clips
  move with what `ops::along` says belongs to them. An item never lands on another one of its track:
  `free_track` finds room or adds a track. Captions share theirs. `taken` and every selection skip
  locked tracks, and a press on one lights its lock and says so.
- **Speed of the timeline.** Rows, the items in view and the caption blocks are worked out every frame.
  Captions under 44 points wide are drawn as one block for several, so a zoomed-out edit has some
  dozen labels instead of thousands. `frame_time` in `timeline/tests.rs` (ignored) measures a two-hour
  edit with 600 clips and 2,000 captions, tessellation included: about 2 ms for the whole edit, also with
  everything selected, and under half a millisecond zoomed in, dragging or not.
- **Beats.** `timeline/beats.rs` asks `derive::beats` for each music file once, on a worker, and the
  result is kept in the workspace. Edges snap to beats, or to bars, only while those are 24 points apart.
- **Pictures on the timeline.** `strips.rs` reads each video and still once with
  `veecut_engine::strip` on a worker of its own: at most 240 pictures, 72 px tall, at least half a
  second apart, in one texture. It remembers which file it read for an asset, as the waveforms, the beats
  and the run through a card do, so another file under the same id is read again. A video over 4 gigapixels (about a minute of 1080p) is read at its
  keyframes only, so a picture can be a few seconds early. A clip shows only pictures from inside it
  (`Strip::within`), or its ends would show what was cut away. Each picture is
  the frame at its step, not a later one, and the part of a clip that a crossfade shows under the
  next one gets none. Until a file is read, the picture of its card in Media stands in (`strips::stand_in`). Clips under 6 px wide keep a plain fill. The name and the sound sit on dark bands over the pictures, and only
  the pictures in view are drawn.
- **Spoken language.** A choice under More on the start screen and beside Add captions. It is
  `language` in `my-style.toml`, so every later edit in the workspace uses it.
- **On the picture.** A click pauses a playing picture. Paused, it selects the smallest item under
  the pointer, whose form the inspector shows, or selects the main clip under the playhead when nothing
  smaller is there. It never opens the prompt box or takes the typing focus. Every still comes with
  the box of each item on it (`render_review_frame`, and `render_draft_frame` during a slow drag);
  `Picture::boxes` is replaced with the picture, and a playing picture has none, so a click cannot
  land on an older frame's boxes. Hovering outlines the item, and the selected one stays outlined.
  An adjustment of the whole picture is left out: it has nothing of its own to click. A press that
  moves 4 points or more takes what is under it: a handle of the selected item (`Grip`), or the item
  itself, and the main clip only when it is the selected one. The box follows the pointer and the
  stills are drawn from a copy with `Picture::draft` in it, so captions that dodge a title already
  do. Letting go sends one `patch` from `Scene::changed`. A box goes on the middle and the edges of
  the picture within 6 points, a turn on every eighth, with Shift on one axis or every 15 degrees.
  Captions share one position and size, so dragging one sets `/captions`. Escape cancels. Items on a
  locked track, a style on trial and a project from a newer VeeCut only select. A double-click opens
  the words (`Picture::type_in`) in a field in the row of the player; the picture follows the keys. As long
  as a text stands where VeeCut put it, `Picture::keep_clear` finds it a place again for its new words. `source_view.rs` shows the footage itself in place of the
  picture, to crop it or to pick the colour of a green screen; `Studio::start_crop` opens it.
  `VEECUT_STUDIO_PICTURE=drag|point|type` captures the selected item mid-drag, Point turned on, or
  the words being typed.
- **Add captions.** The Captions tab of an edit without captions. A worker runs `recipes::listen`
  on a copy of the project while editing goes on; the pages are then built for the edit as it is
  and applied in one undo step, turning captions on if they were off.
- **Audio.** Add music lays a file under the whole edit; Change and Remove follow. Built-in sounds
  play on their own output and go in at the playhead through `sfx::place`.
- **Rebuild from transcript.** Caption settings indexes page positions once per document
  revision. Word and line length targets affect future rebuilds. A worker builds pages
  from the words `recipes::heard` returns for the first captions track. Review lists the current and
  proposed words and times side by side, aligned by start time. Only visible rows are
  laid out. When both page edges match, Keep retains the current page's words, emphasis
  and word timing at that occurrence only. Nothing is written if all changes are kept.
  Missing, unrelated or empty transcripts cannot erase captions. Confirmation checks the edit revision and
  re-reads the transcript, then submits the reviewed pages in one undoable batch.
  Escape cancels. `VEECUT_STUDIO_DIALOG=rebuild` shows the review without applying it.
- **Find speech.** Captions, the guide and Cmd/Ctrl+Shift+F open a list of kept lines.
  Studio indexes the selected recording on demand, draws only visible rows and drops
  the selection on a query, recording or edit change. A choice shades the interval on
  all tracks. Play line starts 0.4 s early and stops 0.4 s after the last word, clamped
  to the edit. The padding and frame-snapped playhead are not part of the cut. Before
  a confirmed `CutRange` or an unsent Ask agent draft, Studio reloads outside edits
  and checks the transcript contents again. One cut is one document undo step. The
  draft pins just the recording clips and names the exact timeline interval.
- **Camera and cuts.** `inspector/crop.rs` works out the part of the file that shows
  (`render::math::cover_crop`) and what a new part changes: `focus` when only the place of the
  largest crop moved, else `crop`, and explicit camera endpoints move along. Camera presets use the
  existing `ken_burns` fields, easing and source-space focus. Reverse mirrors the retained trim
  phase. A main crossfade fits half the shorter neighbor, and Whip needs a preceding shot without a
  gap. Choosing a move, a zoom or a transition plays that part (`Wish::Play`). Each change goes
  through the inspector's normal patch and undo path.
- **Playback.** Play starts the picture on the audio device's clock while a separate ffmpeg
  process makes a single-pass preview mix. Sound joins at the current playhead with a short
  fade-in. In an edit over a minute, a cold Play also starts a bridge: a range mix of the
  next 15 s, mixed from 2 s earlier so its limiter, ducking and cleanup have settled. Sound
  joins from the bridge (about 0.25 s on an M5 MacBook, against 4.3 s for a 9-minute edit and
  18 s for a 30-minute one before), the next bridge is queued 8 s before the sound runs out,
  and the whole mix continues on the same player at the frame where the queued sound ends.
  Bridges match the whole mix bit for bit, ducking included: ffmpeg's side-chain compressor
  used to differ by up to about 0.07 from one run to the next under load (in a whole mix too,
  and before lanes) until its inputs got fixed 1,024-sample frames. Each stretch still holds
  back its last 20 ms and the next one crossfades over them, frame by frame (`Blend`), in case
  another filter does not repeat exactly. A held moment that nothing
  follows in time plays as it is. Stretches are cut to whole frames, never with rodio's
  `take_duration`, whose truncated nanosecond count can stop mid-frame and swap the channels of
  what follows. If the queue runs dry, the next sound joins at the clock again with the
  fade-in. "Preparing sound…" shows only while no sound plays. Preview keeps the project's mixing, fades and ducking, limits sample peaks to
  -6 dBFS without boosting quiet sound, and skips export's measured loudness passes. Export
  audio is unchanged. `PreviewMix::commands` takes the job's folder after Studio checks the
  cache; a mix of hundreds of clips is several ffmpeg runs, and `AudioMix` starts each one when
  the last is done. The key hashes the mix arguments and each audible source's size and modification time.
  A picture-only edit that keeps the same audio and duration reuses the WAV. A replacement
  that preserves both size and timestamp requires a cache clear. Ranges and sources without
  timestamps never populate the full cache. Completed mixes use `preview-fast-<hash>.wav` in `.cache`; a mix in
  progress works in a `.preview-<pid>-<n>.part` folder whose lock file, `.preview-<pid>-<n>.lock`,
  sits beside it and is taken before the folder exists (Windows refuses to rename or remove a
  folder holding an open file). The finished WAV is renamed out of the folder, and only the
  newest three stay: each holds the whole edit, 11.5 MB a minute.
  Close kills and reaps the mixer, then removes the folder and the lock.
  Opening a project removes abandoned preview folders and lock files and old PID-named preview
  WAVs; work whose lock another running Studio holds is left alone. `VEECUT_TIMINGS=1` reports
  `first play: video after X s, sound after Y s` from Play to the first advancing frame and
  the sound join. A speech audition holds the clock until audio is ready. If the full
  mix is not cached, only the audition range is mixed. Its
  temporary mix stays under the job lock and never replaces the full preview cache.
  The preview worker closes the device and removes the range mix before signalling
  completion so the audio callback never has to remove files.
  For a cold-cache playback check without a window, run
  `VEECUT_PLAY_PROJECT=/copied/project.json VEECUT_TIMINGS=1 cargo test -p veecut-studio --release preview_first_play_benchmark -- --ignored --nocapture`.
  `VEECUT_PLAY_AT=<seconds>` starts it mid-edit, `VEECUT_STUDIO_FLOW=1` keeps it silent, and
  `VEECUT_TIMINGS=1` also logs each queued stretch of sound (`sound: 15.000-30.000 s queued at 7.160 s`).
- **Capture isolation.** Screenshot and first-edit walkthrough windows request no
  initial focus. Their input hook discards live keystrokes, pointer events and files
  before injecting any requested drop. Regular editor windows keep native input.
- **Drops.** `drops.rs` sorts each dropped path into video, audio, picture, project folder (or
  its `project.json`), skill folder or archive (`.zip`, `.tgz`, `.tar.gz`), or other. One
  function, `resolve`, decides what a drop does from the screen and the zone under the pointer
  (whole window, timeline, picture, left panel), and both the hover layer and the drop use it.
  The hover layer dims the window, outlines the zone and names the result; on the timeline it
  names the file, the receiving track and the time the clip will start at (on the main track the
  next cut), adds "later clips move" when the insert pushes main-track clips along, and draws the
  insertion line on the receiving row only (across all rows when the engine picks the track). On the
  start screen media, folders and text files go in the box and are used where they are. In the
  editor one media file is imported and placed, as one undo step; several go to Files; a
  project folder opens; a skill opens the Styles window with the add job running. What is on screen can say what one
  file is for (`held`): a folder of several skills over the Styles window, a picture over the Generate form;
  anything else is named in the error banner. Imports are probed on a worker, and a result for
  a project that was closed meanwhile is dropped. winit reports no pointer position during a
  file drag, so a real drop lands on the whole window (media at the playhead); the zones are
  reached through `VEECUT_STUDIO_DROP` and `VEECUT_STUDIO_DROP_ZONE` until that changes.
- **Export** (`export.rs`, `export_done.rs`, `export_section.rs`, `export_history.rs`). One window that is
  the form, then the progress, then the finished video. A style being tried is kept or left out first.
  `PLACES` are the cards, each with the person's own frame in that shape; the project's size gets a
  card of its own when it is none of theirs. Another shape is a private copy that went through the action
  `change_shape` (`fitted`), as from the menu of ratios under the picture: a screen stays whole, and
  captions and faces keep their place. A worker makes these copies with the pictures on the cards;
  the large picture and the export use the same copy. `Level` is the quality: 4K only
  raises `RenderOptions` width and height, so text is drawn larger and the layout stays.
  The preview starts at the playhead and scrubs independently. Only one frame is requested
  at a time; the output dimensions, frame time and document revision identify the result. The cards'
  worker starts after it.
  `Save` is what gets written: the video, its captions (`captions::to_srt`, `to_vtt`) and the shown
  frame as a JPEG in the project's size, all under one name and never over a file. The name is the
  project's as it is now, with a number from the second on; `Workspace::note_export` remembers whose it
  is. Sound takes the place of the video and goes through `render::export_sound`. Only the captions and
  Only the cover are in the menu and need no ffmpeg. A number held only by captions or a cover is
  skipped for the next name.
  Export waits for missing media the edit uses, and in final quality for flagged footage, whose row
  links to its page. `checks` names everything `to_check` counts: the notes of the first cut and what
  the requests of this session found (`open_findings`), up to two by their own words. A picture that
  is cut off has the button that shows all of it right there.
  While it runs the window shows the frames `export_shown` hands out; closing it leaves the export
  running, and the row of the prompt box names the stage and its percent. The worker then runs
  `qa::check_with` on the file and reads one frame back from it. `findings` puts what the check found
  into plain words. Make it louder beside a quiet one sets the project's own loudness target to -14 LUFS, as
  one undo step, and exports again. The result shows again until the edit's revision changes; `Export::result` keeps it
  for First steps until the next export or another project.
  `VEECUT_STUDIO_DIALOG=export` waits for the pictures; `VEECUT_STUDIO_EXPORT_ASPECT` selects a preset.
  Only a part starts around the scrubbed frame, at five seconds or half the frames
  in a shorter edit. First and last frames are inclusive. Dragging an end shows its frame; I and O mark
  the shown one unless typing. A mark past the other end takes it along. The picker rejects a changed
  project revision and a whole-edit range. Export part converts those
  marks to the renderer's half-open time interval on a private snapshot with the form's
  shape, quality and rights checks. It uses a new `outbox/<slug>-v<n>-section.mp4`.
  It does not finish First steps or change their last full
  file. Back or Escape restores the preview time. `VEECUT_STUDIO_DIALOG=section`
  captures the picker without exporting.
  Earlier exports scans `Workspace::project_exports` on a worker at open and Refresh.
  Versions, Parts and Finals are separate lists, highest number first.
  Refresh keeps the selected group if possible. Known parts do not trigger a warning
  for being shorter than the edit. Only visible rows
  are laid out. File actions recheck that the selection is a regular file with unchanged
  size and modification time. Browsing never completes First steps or changes what was found.
  Escape or Back restores the form and updates only an untouched automatic
  filename. A project switch drops the list and its pending scan. `VEECUT_STUDIO_DIALOG=exports`
  waits for the listing and the selected file’s details without launching a player.
  Resolve or Final Cut saves the hand-off where the person chooses and says what stays in
  VeeCut. `VEECUT_STUDIO_DIALOG=handoff` saves it to `outbox/handoff.fcpxml`.
  After 180 ms on one selection, a worker probes only that local MP4. Multiple selections
  cannot queue probes. Refresh and selection changes retire any earlier answer. The file
  must still match before and after inspection. Studio compares container duration with
  the current timeline, allowing one video frame or 50 ms, whichever is longer. A difference
  is not a diagnosis: the file may be a range, a prior edit or a different revision.
  The form lists missing media, review notes still open and requests that failed or were
  interrupted. Look opens the bar's "to check" list without clearing the clip selection. Back to
  export, Escape or the Export command resumes the same form and scrub position in this project only.
  `VEECUT_STUDIO_DIALOG=review|failed` captures either list. An export running
  for a previous project can still be watched and stopped but cannot complete this
  project's First steps. Media > Generate shows Higgsfield's balance beside the gear; Connections has the
  plan, today's spend, Sign out and Check again under Account.
- **Text size.** Small, Medium or Large in Settings sets egui's zoom factor at once and
  saves `[studio] text_size`; controls at rest have a 3.4:1 outline (`theme::FIELD_LINE`).
- **Startup** loads the skills catalog independently of agent checks, so the welcome screen, editor
  and styles do not wait for agent sign-in probes. `config.toml` is read before the first frame, so
  no choice the person has not made ever shows. The catalog refresh runs in the background and stays
  silent when it fails, so an offline first run does not open on an error; Refresh on the Styles
  screen reports in full.

`VEECUT_STUDIO_FLOW=<empty folder>` in a workspace without projects walks that first edit with
the same calls the buttons make (`flow.rs`): sample clip, first cut, three seconds of silent
playback, previewing just Arcade captions on a scratch copy, applying them, Export at
the default quality with its check, closing the dialog and reopening it on
the result. It fails when the draft opens without its receipt or the guide, when the exported
file is missing or the check finds a problem, or when Studio shows any error; each step saves a
screenshot, and `veecut studio` then exits non-zero. With `VEECUT_STUDIO_GIVE=<paths>`
(separated like `PATH`) or `VEECUT_STUDIO_QUERY=<words>` those go in the box instead of the sample, as
the kind in `VEECUT_STUDIO_NEW_KIND`, and the walk ends when the draft is open. With
`VEECUT_STUDIO_ASK=<request|request>` it types each request after that, says on stderr what came of
it, and exports; it fails when a request changed nothing. It needs no desktop automation, network,
speech model or agent account.

### Requests, notes and circles

A request is a `Note` (`notes.rs`), whoever does it: `agent` is `None` for VeeCut itself, and then
`steps` has the engine's actions. The project's self-ignoring `.veecut/notes/` folder holds the list
(`index.json`), the project before and after each request, and the picture of a circled spot. Nothing
is written into `project.json`: a request is no edit, and a marker would add an undo step and could
trigger a style. Lists from older versions load as they are.

A request points at things, each with a number the words use ("clip 2", "area 1"): items by ID,
moments, stretches of time and circled spots. They go to an agent as lines with IDs, times and
fractions of the picture (`NoteAnnotation::things`), together with the words and result of the
request before, for "a bit bigger". The live selection counts until the first letter is typed and is
then kept with the draft. Queued requests move along with cuts (`Note::follow`).

Point, right of the clock and in the box, takes the next circle on the paused picture, a clicked
item or a drag along the ruler, and then turns itself off, as it does on Escape. It pauses playback,
and is off while a style is tried or a section is marked. Only sharing the picture of a circle puts
its path in the agent's prompt; the agent may send it to its model provider. A circle on a picture
that has changed since is refused.

Ask in Only a part marks a time interval instead of the live selection. It opens an empty box,
highlights the interval, and suspends the export form. `VEECUT_STUDIO_DIALOG=section-note` captures
this state. The list saves the exclusive end and preview size alongside the original playhead and
fps. Both marks are inclusive in Studio and the shared agent prompt, which also gives the half-open
interval in seconds. This is a scope instruction, not a restriction on what the agent can do. Studio
checks the visual revision before queueing, on retry and at dispatch. A marked section always goes to
an agent.

Requests run one at a time. A built-in one runs on a thread with a copy of the project; when the edit
changed meanwhile, it runs again on the new one, and it lands as one undo step or not at all. An
agent saves as often as it likes: `reload_external` adds one undo step for all saves of a run, unless
somebody edits in between, which starts another. Stop, a failure and reopening Studio pause the
queue. Interrupted agent runs are marked Unknown and never sent again by themselves. An interrupted
built-in one left nothing behind.

Undo of a request undoes its step when nothing came after it. Otherwise `edits_since` counts the
later edits on the undo stack, the row asks, and going back to the saved project before the request
is one step of its own. Cmd+Z and Redo over the same step do the same to the request, found by the
fingerprints of the project before and after. The words, what they pointed at and the selection come
back when the box is empty; a circle has to be drawn again.

Compare (`compare.rs`) loads the saved edits, not today's project. Its clock runs on the footage of
the first edit, and `Moments` from `landing.rs` finds the same moment in the second, so both pictures
stay on the same words after a cut. `changes::side_by_side` lists the differences to step through.
One worker holds the two snapshots while the dialog is open; only one pair is in flight and only the
newest seek waits. Looking around does not write a file, change the playhead or run an agent.
`VEECUT_STUDIO_DIALOG=compare` captures the latest request with both snapshots.

A run that ends because the agent could not work pauses the queue and checks readiness again. While
readiness is being checked, requests for an agent wait and built-in ones do not. The next connected
agent may finish a request; its row then names the agent and model that did the work. An agent whose
last check failed is not tried, so the first to start is the one the window names. "Send again", on a
failed row, queues a copy and runs it next; the failed one and its undo stay as they were.

## Skills and look packs

Modules `look/` and `skills/` (`mod.rs` for the catalog, `add.rs` for imports). A skill is a
folder holding `SKILL.md` (frontmatter `name` and `description`; YAML folded `>-` and literal `|`
descriptions are read as joined text) with instructions for agents. It may also hold
`veecut.toml`, a look pack VeeCut applies with its own renderer, and `fonts/` (`.ttf`/`.otf` with
their licence), `sounds/` and `music/` files the pack refers to. Anything else, scripts included,
is kept for reading and never run. Each skill lives in both `.agents/skills/<name>/` and
`.claude/skills/<name>/`.

### Look schema 2

```rust
pub const LOOK_FILE: &str = "veecut.toml";
pub const SECTION_NAMES: [&str; 9] = ["canvas", "look", "captions", "text", "clips", "transitions", "overlays", "music", "sfx"];
/// Readers accept schemas 1 and 2. New and captured packs use schema 2.
pub struct LookPack {
    pub schema: u32,
    pub parts_only: bool,                      // schema 2: touch only declared sections
    pub kinds: Vec<VideoKind>,                  // recipes it suits; Studio's New edit switches to the first
    pub aspect: Option<String>,                 // 9:16, 16:9, 4:5 or 1:1; sets the canvas size
    pub captions: Option<CaptionPatch>,         // every CaptionStyle field, each optional
    pub look: Option<Look>,                     // the whole-frame project look
    pub background: Option<Color>,              // canvas background
    pub text: BTreeMap<TextPreset, TextStyle>,  // patches every existing text item of that preset
    pub overlays: Vec<OverlayLook>,             // text items the look adds
    pub clips: Option<ClipLook>,                // grade (Treatment), motion (hold/push/glide), fit
    pub transitions: Option<TransitionLook>,    // kind, duration, every (each Nth main-track cut; default 1)
    pub sound: Option<SoundLook>,               // text and cut cues, music bed, music_db
    pub fonts: Vec<String>,                     // relative to the skill folder; empty = every fonts/*.ttf|otf
    // Schema 2 also supports pack metadata, variables, slots, named motions, templates and triggers.
}
pub struct OverlayLook { pub preset: TextPreset, pub text: String, pub position: Option<Point>, pub style: TextStyle,
                         pub start: f64, pub end: Option<f64> /* None = project end */,
                         pub anim_in: Option<Anim>, pub anim_out: Option<Anim> }
/// Reads the manifest even if the pack requires a newer VeeCut.
pub fn manifest(skill_dir: &Path) -> Result<Option<Manifest>>;
/// Checks capabilities, then parses and validates the full pack.
pub fn load(skill_dir: &Path) -> Result<LookPack>;
pub struct ApplyInput {
    pub vars: BTreeMap<String, String>,
    pub slots: BTreeMap<String, Vec<String>>,
}
/// Plans without saving. Returns each trigger's firing times and the planned op count.
pub fn plan_report(ws: &Workspace, project: &Project, project_dir: &Path, skill_dir: &Path, input: &ApplyInput) -> Result<PlanReport>;
/// Loads, plans and runs one ops::apply_all. Returns the op count.
pub fn apply(ws: &Workspace, project: &mut Project, project_dir: &Path, skill_dir: &Path, input: &ApplyInput) -> Result<usize>;
/// Plans one declared section without changing Project.style; the caller applies the ops once.
pub fn section_plan(ws: &Workspace, project: &Project, project_dir: &Path, skill_dir: &Path, section: &str) -> Result<Vec<Op>>;
/// Plan from the definition Studio has already checked against its visible card.
pub fn section_ops_for(ws: &Workspace, project: &Project, project_dir: &Path, skill_dir: &Path, pack: &LookPack, section: &str) -> Result<Vec<Op>>;
/// Scratch project matching either the full card or just one declared part, without source hashing.
pub fn thumbnail_project(ws: &Workspace, project: &Project, project_dir: &Path, skill_dir: &Path, pack: &LookPack, only: Option<&str>) -> Result<Project>;
/// The project's static look settings as a new schema 2 pack.
pub fn capture(project: &Project) -> LookPack;
// MixCapture::new(ws, project, project_dir) reads available parts; select(&[String]) returns a scoped pack.
```

Schema 2 adds `[pack]` (manifest), `[vars]` (default values), `[slots]` (ordered user
inputs), `[motions]` (named keyframes), `[templates]` (layers and timing) and `[[triggers]]`
(timeline events). `kinds` still groups styles by the videos they suit. `genre` and `tags` in
the manifest describe the style itself.

- `look::CAPS` lists the binary's capabilities, such as `motion`, `shape` and `fx.grain`.
  `skills check` shows style details, input slots and capabilities derived from a compatible pack.
  A manifest requiring an unsupported feature reports `This style needs a newer VeeCut
  (missing: fx.future)` before VeeCut parses the rest of the pack.
- A look is one batch. Triggers expand templates into ordinary timeline items. A template reuses
  an overlay track with its `track` name or ID, or creates one with that name and uses it as the ID
  when available. `{word}` strips edge punctuation; `{phrase}` and `{sentence}` preserve it.
  Nothing resolves templates at render time. Full apply records the style name, variables and slots
  in `Project.style` in the same batch; the caller saves one undo step.
- `Project.style_parts` maps each section to the last installed pack that supplied it:
  the registry `id` and the SHA-256 folder `digest` used by `skills check`, omitted if
  unavailable. Project digests use `/` on all platforms. Existing install and update
  receipts keep their native separators. Legacy files start with no part history.
  No sources are guessed or fetched.
  A section with no target gets no new source. Clearing a generated section clears its
  source. Other edits leave the history alone. Changing packs on disk does not replay
  them on the timeline. The map is a record of application, not a lock on later manual edits.
- Looks > Styles in Studio checks recorded sources on a worker and offers Check again.
  It discards answers for replaced checks. CLI and MCP `status` report `base_style`
  and `style_parts` with `current`, `changed`, `missing` or `unchecked` state. Checks
  hash a contributing folder once per request, even when parts reference different
  revisions. Thumbnails skip provenance work and replay the visual and audio ops.
- Full apply and `section_plan` share section planners. Every section returned by
  `LookPack::sections` is selectable; an undeclared section errors with the available names.
  Isolated application leaves `Project.style` untouched and includes only the fonts and media
  dependencies needed by the selected section. The caller runs one atomic `ops::apply_all` batch
  and saves one undo step. `overlays` includes fixed overlays and trigger-generated layers.
- An `images` slot cycles its pictures unless it sets `on_empty = "skip"`, which omits layers
  referencing the slot after its last picture. Keyword and emphasis triggers ignore common English
  function words and words spoken for less than `min_word` seconds (default 0.25). `end_before`
  sets how early a trigger must fire relative to project end, after `offset` is applied.
- Sound refs are a file inside the skill folder (`sounds/pop.wav`) or `kit:<slug>`, an
  `sfx::Sound` in snake_case. `load` refuses absolute paths, `..` and missing files. `text` cues
  land on text entrances and `cut` cues on main-track cuts, both placed by `sfx::place` on a
  scratch copy. `music` loops under the whole project with 1.5 s fades, at `music_db` or, without
  it, the `sfx::bed_volume` rule. New sound assets arrive as `/assets` and `/sources` set ops, and
  pack fonts as a `/fonts` set op with absolute paths.
- Items a look adds get reserved ids: `look-overlay-*` for overlays and `look-sound-*` for cue and
  bed clips. Full apply first removes all items whose id starts with `look-`, so applying the same
  look again, or another one, replaces them instead of stacking. Isolated `music`, `sfx` and
  `overlays` application replaces only the previous generated content of that section. Ordinary
  text and hand-placed sounds stay; manual items must not use the `look-` prefix.
- Clip grade, motion and fit skip the speaker: a main-track video in a talking-head or documentary
  project whose asset has a transcript (`transcript.json` or `transcript-<asset>.json`). They apply
  to images, B-roll and source videos on overlay tracks, explainer main-track clips and documentary
  main-track B-roll.
- Text overrides patch the items present at apply time. Text added later keeps its preset default
  until the look is applied again.
- **Save this style** (`save_look.rs`) captures a nonempty selection and starts with the parts that differ
  from a new project's. The typed name becomes `[pack] name`, its `workspace::slugify` the folder. A
  schema-2 `parts_only = true` look declares
  the `parts_only` capability so older readers refuse it. The planner scopes preview, apply
  and cleanup to declared parts and keeps `Project.style` and unrelated generated items.
  The canvas part saves background only. Overlays include fixed `look-overlay-` text, not
  trigger expansions. Sound comes from the recorded music or sfx recipe only while the
  installed pack matches its id and digest, an audible generated item remains and all selected
  references are built-in `kit:` sounds. No external sound, footage, font or transcript files
  are copied. Studio prepares this on a worker using the shared project snapshot. An edit or
  project switch invalidates the dialog. `VEECUT_STUDIO_DIALOG=mix` captures it.
- `capture` keeps caption settings, the project look, the background, the first style override
  seen per preset, `look-` overlays (one that ends with the project keeps an open end), the first
  eligible visual clip's grade, fit and nearest hold/push/glide motion, and the main-track
  transition pattern. It leaves out kinds, aspect, sound and fonts, whose files may live outside
  the new skill, and the exact Ken Burns path.
- `Project.fonts` paths load through `Graphics::load_project_fonts`, which loads each new file once,
  skips missing ones and refreshes `font_families()`. `render_frame`, `FrameStream` (and so
  export), recipe and CLI caption reports and `veecut frame` call it before drawing or measuring.
- `EditRequest.skill` names an installed skill. `Job::finish` applies its look after the recipe has
  built and aimed the project, then validates, saves and renders; the summary gains
  "Applied look NAME (N changes)". A missing skill or `veecut.toml` is an error.

### Style catalog policy

| Source | Policy |
| --- | --- |
| Built-in | Embedded and installed by `veecut init`. First-party MIT text and settings, no third-party assets, no required slots, suitable for at least two video kinds, under about 100 KB per style, and covered by the pack tests. Keep the list to about six styles. |
| First-party add-on | Stored under `looks/<name>/`; the binary embeds the `looks/index.json` catalog, not the packs. The index describes the style, its requirements and preview, and where to fetch it. Install with `veecut skills add veecut:<name>`; the importer checks the digest. |
| Third-party | Installed explicitly with `veecut skills add SOURCE`. Never embedded or included in the first-party style index. The importer reports licence notes and does not run scripts. |

Studio lists uninstalled first-party add-ons in Looks > Styles and in the Styles window under Find more, with a preview image
when available. It keeps search and category controls above the scroll area.
For this video includes unrestricted mixes as well as styles matching the project kind.
Saved looks (`parts_only`) stand first, under Mine, whose plus opens Save this style; Mine in the
category menu shows them alone. Cmd/Ctrl+F in Styles focuses this field. Up and Down
select a result, Enter previews it, Escape clears the query. Studio caches filtered and sorted
indices until the search, category, kind, base style or installed list changes and only lays out
visible cards. A card shows the style on the frame at the playhead: a click tries it, a
double-click applies it, and its menu (the three dots or a right-click) has Try, Apply, Use
only… and Info, which names the affected parts. Look again, in the Styles window, reloads local styles and discards
stale thumbnails without downloading anything. `VEECUT_STUDIO_TAB=styles` accepts
`VEECUT_STUDIO_QUERY`, and `VEECUT_STUDIO_PART` selects a declared section name.

The menu What it changes shows the last sources and browses a single part across all installed styles
and mixes. Switching scope cancels the old audition, clears search and resets scroll. Closing
the part returns to the previous category. Only matching cards appear, with the last source
first. Enter, Try and thumbnail drops audition that section. Apply uses the same section
planner as Use only… and makes one undo step. Music and sound-effect tiles show sound names
rather than decoding identical frames. In the normal browser, a card's Use only… lists the pack's
declared sections. Clicking a section
name applies it in one undo step. Its Try button or dragging the name to the picture
runs the section planner on the current edit and previews the ops on a scratch copy.
The drag carries the project epoch, revision and displayed style definition. A changed edit
or definition cancels the drop. Studio compares the disk definition with the card at use
time and plans from the checked pack. When an audition has a recorded source digest,
Apply verifies the installed files too. A local rescan keeps unchanged preview and picker
definitions, drops replaced ones and invalidates cached thumbnails. Success, failure and
cancellation of a Studio agent run request a local rescan; requests during an active skill
job coalesce into one further scan. The optional catalog download is separate from the
local list and cannot overwrite it.
The Styles window (`skills_window.rs`) is a `kit::dialog` opened from Settings, the menu of Looks > Styles and a
dropped skill. It opens on Yours with the keyboard on the chosen style. The add row is under Find more, and in
Yours while it has something to say; what it, a card or a menu asks for is one `SkillJob` at a
time on a worker, and its answer comes back to `skill_job_done`, which selects and reveals a new style,
offers to show a new skill in Connections, or puts one plain sentence under the row. The engine's `--force` refusal becomes "Add anyway", the only
way to a repository that is not graded SAFE. Yours draws installed looks with the Styles cards and their
worker (`LibraryPreviews::style`); without footage they show `look::sample`, the look on a drawn picture.
The chosen one's facts stand at the right with licence, source and scripts folded under Details, never as
a `path:` string. `about` has one plain line for each of VeeCut's own; their `SKILL.md` speaks to agents.
Skills without a look are rows at the end of Connections (`agent_skill_rows`). Removing asks once. Find
more shows VeeCut's styles as cards and under them the synced catalog, first `skills::recommended` for the open video, with a tick on what is here;
without a catalog it asks for one unless `auto_sync_hours` is 0. `VEECUT_STUDIO_SKILLS=1` opens the
window for a capture. Styles whose requirements
are missing show "Needs a newer VeeCut." Apply opens a picker for slots and colours when the
style offers them. Picture slots start with the project's pictures in asset order and also
offer pictures from the workspace inbox.

The Files tab only lays out visible rows. Cmd/Ctrl+F focuses its local search. Filename
and Higgsfield prompt matches are recalculated on a query or document change. Escape
or revealing a generated file clears the filter. Video and
picture thumbnails share the Styles worker and its 48-entry texture cache. File keys use
the project epoch and asset path, so relinking and switching projects select new thumbnails.

Visible installed styles use the same compositor as the main preview. One background worker
draws thumbnails at 320 pixels on the long side, cached by style, part, project revision and playhead
rounded to half a second. Try plays the style on a scratch copy. Apply commits the planned
ops as one undo step; Cancel leaves `project.json` unchanged. A card's preview is a drag source
(`StyleDrop`); the picture outlines on hover. Dropping a whole card runs the same path as
Apply. Dropping a single part previews it. Whole and section previews use the same Apply, Cancel and export
decision. Cards for the timeline are drag sources too (`timeline/cards.rs`). The payload is a
`TextPreset`, a `TransitionKind`, the ID of a file in the project, or for anything else a
`timeline::Dragged` that says its name, the kind of track it goes on, how long it is and its ops. The
timeline shows where it will land, finds it a track with room and selects what was added. Its ops are
made from the project as it is when the card is let go. A transition goes on the cut nearest to the
pointer.

### Importing skills (`skills/add.rs`)

```rust
pub fn add(ws: &Workspace, source: &str) -> Result<InstallReport>;   // InstallReport also carries notes
pub enum Origin { BuiltIn, Catalog(String /* repo */), Added(String /* source */), Own }
pub struct InstalledSkill { pub name: String, pub description: String, pub dir: PathBuf, pub origin: Origin,
                            pub has_look: bool, pub notes: Vec<String> }
pub fn installed_skills(ws: &Workspace) -> Result<Vec<InstalledSkill>>;   // folders in .agents/skills with a SKILL.md
pub fn installed_skill(ws: &Workspace, name: &str) -> Result<InstalledSkill>; // exact entry, same checks, no reads of sibling packs
pub fn applied_source(ws: &Workspace, dir: &Path) -> Result<Option<StyleSource>>; // identity of a registered style folder
/// SKILL.md plus the given look or a commented schema 2 template, written to both roots.
/// Refuses existing, unsafe or built-in names.
pub fn new_skill(ws: &Workspace, name: &str, description: &str, look: Option<LookPack>) -> Result<PathBuf>;
/// Includes name, registry `id` (`builtin/NAME`, `OWNER/REPO/NAME` from the catalog, else
/// `local/NAME`), `digest` (SHA-256 of the installed folder, so a manifest, font or sound change
/// shows), declared `sections` (`canvas`, `look`, `captions`, `text`, `clips`, `transitions`,
/// `overlays`, `music`, `sfx`, from `LookPack::sections`), kinds, fonts, script/licence notes,
/// manifest, slots, derived capabilities and a compatibility error if the manifest requires a
/// newer VeeCut. Checking is read-only. Applying records id and digest for the parts used.
pub fn check(ws: &Workspace, name: &str) -> Result<CheckReport>;
```

`add` takes an existing folder, `.zip`, `.tar.gz` or `.tgz`; a GitHub `owner/repo` or github.com
URL, which goes through the catalog `install`, so grading applies; a Google Drive file link
(`/file/d/ID/...` or `?id=ID`), fetched from
`https://drive.usercontent.google.com/download?id=ID&export=download&confirm=t`; a public Google
Drive folder link (`/drive/folders/ID` or `/drive/u/N/folders/ID`), whose page (at most 8 MB) is read
by `drive_folder_archive_url` for the single `.zip`, `.tar.gz` or `.tgz` it holds (none or several is
an error listing the names) before the same file download, with the folder URL kept as the source; or
any other https
URL to an archive. Every folder holding a `SKILL.md` becomes a skill named from its frontmatter,
with `-2`, `-3` and so on after a clash.

Content is staged and validated before anything installed changes. Links and special files are
refused, as are absolute, `..` and drive-letter paths; `.git` and `node_modules` are skipped. An
archive may be at most 200 MB and so may its expanded content, for catalog installs too; files over
25 MB are skipped and reported, and zips inside the archive unpack at most four levels deep. A
redirect to plain HTTP and a symlinked skill root are refused. Nothing is executed. Notes list the
scripts found (`*.sh`, `*.py`, `*.js`, `*.mjs`, `*.ps1`, `package.json`) with "VeeCut never runs
these", and the licence files or "No licence file: personal use only; do not redistribute". When a
skill folder holds scripts, `mark_scripts` inserts
`SCRIPT_NOTE` after the frontmatter of both installed `SKILL.md` copies (once; catalog installs
too), telling agents not to run its scripts or install its tools; the lock digest is taken from the
source before that. The workspace `AGENTS.md` block and the core skill carry the same rule. Adding
the same source again replaces its folders. `LockedRepo` also records the branch, a digest of
each installed folder as left on disk (so a local edit can be told from a fresh install), and a
link's ETag and Last-Modified.

A pack's `requires` lists the capabilities it uses (`fx.<effect>`, `text.<preset>`,
`grade.<look>`, `transition.<kind>`, `kit.<sound>`, `words.content`, `filter`, the `blend.<mode>`,
`shape.<kind>` and `anim.<name>` that came with project format 5, and the older plain names).
A pack cannot carry a LUT file, so `capture` leaves out a filter that reads one.
`new_skill` and `capture` write it from what the pack uses, `skills check` notes any left out,
and a pack that names something this build does not know is reported as possibly needing a
newer VeeCut instead of as a raw parse error. A new variant, field or kit sound adds an entry to
`look::CAPS` and a rule in `LookPack::capabilities`.

`LockedRepo` gains `source` (`path:/abs` or `url:https://...`; `None` for GitHub), `sha256` (the
archive bytes, or a deterministic folder digest) and `notes`. All three default, so older
`skills.lock.json` files still load. Non-GitHub entries use `repo = "local/<first skill name>"`
and store the digest as `commit`.

The core `veecut` skill and the Arcade, Editorial, Skylight and Graphite looks are `BuiltIn`: noted "Licence: MIT (VeeCut)",
never warned about a missing licence, reserved case-insensitively against imports, `new_skill` and
lock entries, and never removed. A lock entry with a source is `Added`; one without is `Catalog`,
which shows GitHub's SPDX licence when known. Any other folder is `Own`. `remove` takes a skill
name, a source, a repo or a GitHub URL. `check` keeps only lock notes the fresh scan does not
cover, with paths relative to the skill folder, so no note prints twice.

### Native devices for looks

Timings and sizes follow published measurements from Jad M.H's Arcade Motion Graphics and Motion
Graphics V3 (see CREDITS.md); the code is new.

- `Treatment.pixelate: f32` (serde default 0 = off, valid 0..=1): nearest-colour blocks of
  `round(pixelate × canvas height)` pixels on that clip; the arcade look uses 0.012.
- `TreatLook::SoftMono` (`soft_mono`): black and white from 0.10 to 0.90 with gentle contrast.
- `TransitionKind::Pixelate` (`pixelate`): the incoming clip starts at blocks of 0.08 of the
  height and resolves to sharp in six held steps. It is a cut effect on main and overlay clips;
  Studio's default length is 0.4 s.
- `TextPreset::Marker` (`marker`): dark `#1C1B1E` text over a `#D97757` band at 0.62 alpha with
  0.25 em padding and scaled 4 px corners, wiping in left to right over 0.35 s (quadratic
  ease-in-out).
- `TextPreset::Meter` (`meter`): a twelve-segment bar lighting floor(progress through the item ×
  12) segments, with the text as an optional label on its left. It defaults to the top left of
  the safe area, and caption placement avoids its whole footprint. Spanning the project makes it
  a story progress bar.
- Marker and Meter default to no entrance or exit animation.

#### Transitions, effects and their cards

- `render/transitions.rs` holds what a cut looks like. `on_layer` changes the entering clip's own
  picture, `on_frame` the finished frame. The kinds that show both clips (`TransitionKind::joins`)
  are a `Join`: `draw_join` in `compose.rs` draws each clip as a whole frame and `Join::draw` mixes
  them. The cut is in the middle of the transition. The clip that is not playing yet, or no
  longer, is held on its frame nearest to the cut, so its decoder keeps running and only the next
  one opens early. At progress 0 and 1 the bytes are the clips' own.
- `join` shortens a transition to the room the two clips have, so neighbours never overlap. On an
  overlay track the clip comes in alone inside its own frame, over the overlay that ended there
  (`held_under`). The first main clip comes in from the empty picture.
- Zooms, the spin and the shake are one `Camera` seen at two times; the difference is the motion
  blur (`Work::smear`: a picture averaged with itself a half, a quarter, an eighth of the way back).
  Pictures seen from afar go on mirrored past their edges.
- `render/effects.rs` draws the effects since format 5; `fx.rs` has the older ones and the tools
  both share. Moving effects go by the frame's time and repeat every `1 / speed` seconds (`dust`:
  48 changes). Sizes left at 0 take the default in `Fx::params`, and so do speeds that have one there.
- `render/skin.rs` is `smooth_skin`. It works on the picture shrunk to about 288 x 288 pixels' worth
  and adds the difference to the full one, so what is finer than a pore stays as it is. A mask says
  what is skin: by colour (red against green and green against blue, which stay the same in bright
  and dim light), without what has much contrast in a small space (eyes, lips, hair, glasses). Where
  `Project::faces` knows the footage, `Faces::on_clip` and `Faces::on_canvas` follow the face from
  one sample to the next; the mask then takes the colour of that face, and keeps to the face and
  neck. A guided filter over skin alone takes out blotches (a thirtieth of the face box) and,
  weaker, shine and small shadows (twice that). All sizes follow the face box, or 0.29 of the
  picture without one, and nothing has a hard limit, so previews match exports and nothing flickers.
- `look::skin(&Item) -> Option<f32>` reads its strength on a clip and `look::set_skin(&Item, f32) ->
  Vec<Op>` sets it, as the first of the clip's effects; 0 takes it off. Neither looks for faces;
  the action `smooth_skin` does.
- `ops::every_cut(&Project, Option<&Transition>) -> EveryCut { ops, cuts, skipped }` puts one
  transition on every main cut, or takes all away, as patches for one `apply_all`. It uses at most
  half of the shorter clip, leaves out cuts where less than half the length would fit, and spaces
  flashing kinds at least 0.4 s apart. A crossfade lengthens the clip before it by the blend, so
  nothing on the timeline moves; a cut whose file has no more to show is left out. Where both clips
  show one recording and something was cut out between them, it sets `Clip::over_still`: what the
  earlier clip lends was cut out, so its last picture stands still and it is silent. Files a tool
  made count as the recording they were made from (`derive::same_recording`, by name).
- `render::Gallery` draws cards of 12 small frames (`Sample::{Effect, Transition, Text, TextLoop,
  Filter}`) through `render_at`, about 5 ms each. Keep one per worker thread; `STILL` is the frame
  to show at rest and `SECONDS` the length of a round. The pictures are drawn in code, or the first
  is a frame of the person's edit.
- Press Start 2P (OFL, from upstream Google Fonts) is embedded and preferred over an installed copy.
- Kit sounds `chiptune` (a seamless 27.4 s loop, 16 bars at 140 BPM), `coin` (0.25 s, 988 to
  1319 Hz) and `blip` (a 45 ms pip). Kit v3 adds `tonal_pop` and `shimmer` for Graphite,
  plus `forest_night`, `heart_thud`, `breath_in`, `breath_out` and `twig_snap` for Eyeshine.

## Command line (`veecut`)

Commands that work on a project take `-p/--project P` (a slug, a project folder or a
`project.json` path); without it they use the most recently changed project in the workspace.
A name without the slug's date suffix resolves when exactly one project carries it; several
matches are an error listing their slugs. CLI and MCP share this resolver. Folder and file paths may be absolute, relative to the
current directory or relative to the workspace. CLI `-p` works before or after the
subcommand. Without `--workspace`, an existing folder or `project.json` path discovers its
owning workspace, even from outside a workspace. An explicit `--workspace DIR` is
authoritative; MCP stays rooted in its server workspace. Both reject project paths outside
the selected workspace, including symlink escapes. Rooted MCP also confines what it writes
(`frame`/`frames`/`render` `out`) and text files it reads (`edit` `copy` and `script`, `say` `text`) to the workspace; MCP
`ops` takes JSON only. It is declared as a required array of objects with a string `op`, a form every
client's argument check accepts (OpenCode refuses what a tool does not declare); one object or a
JSON string works too. Every output path of `frame`, `frames` and `render` passes
`Workspace::check_output`, so no command replaces a project file, the style, an agent file or a
source recording; frames also stay out of `outbox/` and must end in `.png`, and `render` refuses a
file name that does not end in `.mp4`, `.mov` or `.mkv` before it renders. Times must be finite and
inside the project (`frame --at`, `note --at`, `render --range`); a frame or sheet tile is at most 3840
pixels a side whatever the canvas. Parse errors give the line number and reason without echoing
input. An op with an unknown field, an empty list of ops, or a `cut_range` that removes
nothing is an error; ops that leave the project as it was print "Nothing changed." and add no
undo step. `undo` and `redo` never parse the current project, so they also recover a damaged
one. With no `-p`, a default project that cannot be read is an error that names it and both
ways out; no command falls through to another project. Output to a closed pipe ends the
command normally. Every command
accepts `--json` for machine-readable output. In it, and in MCP results, numbers from `f32`
fields read as `project.json` writes them (`0.045`, not `0.04500000178813934`).
`veecut --version` prints the package version and
the git commit it was built from (`0.1.0 (e6425bc)`, stamped by `crates/veecut/build.rs`;
`unknown` outside a git checkout), so installs on different machines can be compared.

```
veecut init [DIR]                     set up a workspace (folders, built-in skill, agent config) in DIR, else the
                                      --workspace folder, else the current folder
veecut doctor [--ffmpeg]              check ffmpeg, transcription, the cut-out model, agents, the skills catalog and,
                                      inside a workspace, the files that connect coding agents to it; with --ffmpeg,
                                      first get an ffmpeg for VeeCut when this computer has none
veecut connect [AGENT] [--login]      the connected agents' readiness and next step, who else could be connected, then
                                      the workspace's agent files; with AGENT, run its own sign-in in this terminal
                                      when it is signed out (or always with --login), check again and let VeeCut use
                                      it. Never runs an installer; --json only reports (agent files under `wiring`,
                                      null outside a workspace); needs no workspace
                                      For a model provider such as deepseek it takes a key instead, typed or on
                                      stdin, and keeps it once the provider accepts it.
veecut disconnect AGENT               VeeCut stops using it; its own sign-in stays, a provider's key is removed
veecut connect higgsfield             sign in through Higgsfield's own browser consent; never installs or handles tokens
veecut sample                         put the sample recording in inbox/ (drawn here; no network, no speech model)
veecut edit [FILE...] [--kind K] [--aspect 9:16|16:9|4:5|1:1] [--broll FILE|FOLDER...] [--music FILE|NAME]
            [--voice FILE] [--copy TEXT|FILE] [--name NAME] [--hook TEXT] [--language CODE]
            [--clips N] [--about WORDS] [--no-render] [--find] [--motion hold|push|glide]
            [--generate-pictures [--picture-style TEXT]] [--yes]
                                      run the recipe for kind K on the files, or the newest inbox video;
                                      without K, recipes::choose looks at the files and says what it chose; a
                                      folder stands for the media and text in it; what is missing is named
                                      before any work, with a command that works;
                                      reports projects, matching project_slugs, drafts, summary and review;
                                      --no-render gives a preview command per timeline instead of a video;
                                      --about makes clips only of moments in which one of the words is said
veecut status [PROJECT] [--captions]  kind, length, tracks, items with id, time, volume and mute, style sources, drafts,
                                      sections, finals, open notes, missing media, what waits in inbox/ unused, and
                                      the other projects; --captions lists the caption pages too, which are most of
                                      a long edit; --json has no indentation when an agent runs it;
                                      without a project: what waits there and the command to start with
                                      are marked MISSING (`missing` ids in --json)
veecut add FILE... [--role source|broll|music|sfx|voice|image|logo]
                                      bring files into the project as assets; prints ids for add_clip.
                                      Music is laid at once by recipes::set_music, as in Studio; add_clip
                                      ends music where the rest of the edit ends
veecut relink [--in DIR]... [--dry-run]
veecut relink --asset ID --file FILE  find missing media by file name (default: under the workspace) and point
                                      the assets at it again, one undo step; a different kind of media, or one
                                      more than 0.5 s shorter, is refused, and two fitting files are not guessed
veecut copy [--name NAME] [--for-v3]  copy the project to a new folder (for another version or shape); prints its
                                      slug; media stays where it is and undo history is not copied;
                                      --for-v3 (MCP for_v3) omits style part history in the copy and returns
                                      a notice to check caption timing in the receiving editor
veecut transcript [--srt|--vtt|--raw] [--source]
                                      sentence source/timeline ranges to milliseconds; captions as SRT/VTT; raw words;
                                      --source reads the whole recording a clip was made from
veecut transcript-search "PHRASE" [--source]
                                      exact spoken-word matches with word timings and 1-based occurrences,
                                      or when the recording says it outside the edit, or the nearest words when nobody
                                      says exactly that; --source searches the whole recording
veecut cut-phrase "PHRASE" [--occurrence N]
                                      remove one selected match; refuses ambiguous cuts
veecut do ["REQUEST"|ACTION] [INPUT=VALUE]... [--at TIME] [--item ID]... [--dry-run] [--download]
                                      simple edits without an agent, one undo step; without a request, the best next
                                      steps for this edit; --list shows every action (see `actions`)
veecut actions [PROJECT]              the same as do --list; with a project the MCP tool `actions`: what would help
                                      it most, then every action for this kind of video
veecut ops JSON|--file F|-            apply Editor API ops atomically; layout changes also report actual caption bounds,
                                      and a text or picture on a face or a text on another text is named with the op that
                                      moves it off (covered_faces, covered_texts); nothing may start behind the end of
                                      the video, and the answer says when its last seconds have no picture
veecut schema [OP]                    every op with its fields and types, one line each; OP prints that op's JSON
                                      schema; --json without OP is the full JSON schema
veecut list KIND                      names to use in an edit with a line about each: transitions, effects,
                                      filters, animations, shapes, stickers or fonts (MCP: `schema` with `names`)
veecut sticker NAME|FILE [--at T] [--for S] [--loop MOVE]
veecut sticker [--find WORDS]         put a sticker on the video, one undo step, or list the built-in ones; names in
                                      English and Tagalog (MCP: `do` with `add_sticker`)
veecut undo / veecut redo [--times N]
veecut record [--seconds N] [--at T] [--microphone NAME] | --list
                                      a voice-over from the microphone after a count of three; people only,
                                      in a terminal
veecut music [pads|plucks|beat|arcade|forest] [--seconds N --out FILE.wav]
                                      built-in music under the whole edit, or in a file; without a name the list
veecut render --audio FILE [--range A-B]   the sound alone as .mp3, .m4a or .wav
veecut render [--final] [--aspect A] [--range A-B] [--out FILE]
                                      draft to outbox/<slug>-v<n>.mp4, final to outbox/<slug>-final.mp4
                                      optional shape suffix before .mp4: -9x16, -16x9, -4x5 or -1x1;
                                      --range defaults to -v<n>[-shape]-section.mp4, even with --final.
                                      All shapes and sections count toward the next number. Status matches
                                      exact MP4 names for this slug in numeric order within each group.
                                      Range requests never replace files. An explicit section path must be
                                      new and cannot use a reserved full-video MP4 name in outbox/.
                                      Without --range, --out and --final still permit replacement.
                                      Render JSON range is {from, to} in seconds or null for full renders.
veecut frame [--at T] [--width W] [--out FILE]    composited PNG plus caption placement; defaults T=0, W=540
veecut frames [--every S] [--out FILE]            contact sheet; default interval max(length/12, 0.5) seconds
                                      check PNGs default to project .cache; inbox/outbox destinations, including
                                      symlink aliases, and names not ending in .png are refused before rendering
veecut captions [--rebuild [--keep-matching]] [--mode word_pop|highlight|pills|subtitle|off]   (the parser also takes reveal)
                [--import FILE.srt|FILE.vtt [--second]]   subtitles in place of the captions, or under them
                                      --keep-matching keeps the words of pages whose start and end match; a
                                      rebuild refuses another recording's transcript and never replaces pages
                                      with none. An edit without a transcript is listened to first, before
                                      the project is locked. JSON `rebuilt` counts pages, added, removed,
                                      retimed, different_words and kept
veecut voices [--my-voice FILE --consent | --forget-my-voice]
                                      the voices, their languages and what they still need; --my-voice adds the
                                      person's own, and neither flag runs inside an agent run
veecut say "TEXT"|FILE [--voice NAME] [--speed S] [--at T] [--captions] [--download] [--cost|--yes] [--out FILE.wav]
                                      speaks it and adds it to the project as one undo step, or only saves the WAV;
                                      a voice that is not here yet names its size and stops until --download;
                                      --voice higgsfield:NAME costs credits and asks first: --cost only says the
                                      price, --yes agrees to it (also for `edit --script`)
veecut edit --script "TEXT"|FILE [--voice NAME] [--download] [--kind explainer|documentary]
                                      speaks the narration of an edit; the files and --broll are its pictures
veecut handoff [--out FILE.fcpxml]    FCPXML for Final Cut Pro or DaVinci Resolve plus the captions as SRT;
                                      defaults to a new name in outbox/. JSON: path, captions, left_out
veecut note "NOTE" [--at T] [--rule]             pin a note; --rule also saves it to my-rules.md
veecut rules [add "RULE" --words "USER WORDS"]   list or add lasting rules
veecut style [show|set KEY VALUE]
veecut skills [sync|list [--installed [--query WORDS] [--only SECTION] [--mixes]]|search Q|show REPO|install REPO [--force]|update [REPO]|remove NAME|REPO|recommend [--kind K]]
veecut skills add SOURCE             a folder, .zip, .tar.gz, GitHub owner/repo, Google Drive or https link; copied and
                                      inspected, never run; notes list scripts and licence
veecut skills new NAME [--description T] [--from-project [--only PART,...]] [-p P]   own skill or scoped mix
veecut skills check NAME              inspect the manifest, slots, derived capabilities, files and fonts
veecut skills apply NAME [-p P] [--set KEY=VALUE]... [--slot NAME=VALUE,...]... [--dry-run] [--only canvas|look|captions|text|clips|transitions|overlays|music|sfx]
                                      apply in one undo step, or list trigger times without saving
                                      image paths start at the current directory (MCP: project folder);
                                      --only selects a declared section via look::section_plan, including
                                      its required fonts/media, and leaves Project.style untouched;
                                      music, sfx and overlays replace prior generated content of that section;
                                      an undeclared section errors with the available names
veecut edit --skill NAME              style a recipe edit with an installed skill's look
veecut qa FILE [--words]              --words also re-transcribes the render (local unless the config picked Groq)
                                      and lists missing or changed words, with a cut within 0.25 s or a sound
                                      starting within 0.15 s, and a verdict; --json then carries the words report
                                      and the standard report's fields in one object
veecut find "IDEA" [--images|--videos|--music|--sounds] [--from nasa,commons,archive,openverse,pexels] [--count N]
                                      numbered candidates with licence and flags (N per provider, 1 to 20,
                                      default 4), saved to .veecut/find/last.json with the contact sheet last.png
veecut fetch N|ID [--role broll|image|music]
                                      download a candidate (index from the last find, or its id) into footage/
                                      and add it to the project with its source and licence
veecut generate models [--video|--image]
veecut generate video|picture|MODEL --prompt TEXT [--image PATH] [--param NAME=VALUE]...
                [--cost] [--yes] [--add [--at SECONDS]] [-p PROJECT]
                                      quote first; cost works without a workspace; otherwise confirm on a TTY or --yes,
                                      download to Files and import into the selected project; --add places B-roll
veecut generate wait JOB-ID [--add [--at SECONDS]] [-p PROJECT]
                                      resume without creating a job; use the recorded project unless -p overrides it
veecut generate jobs [--reconcile]    pending and finished history; recover interrupted creation, asking only if ambiguous
veecut sources [--approve ASSET] [--flag ASSET --reason TEXT] [--credits]
                                      rights table; --approve is the user's step after checking the rights
                                      and needs an interactive terminal (agents cannot run it);
                                      a final render refuses flagged sources nobody approved
veecut sfx [--regenerate]             the built-in synthesized sound kit: each file's name, length, hit
                                      time and role, and its folder; writes missing files first
veecut cutout --at T --dur D [--outline W] [--mega WORD] [--world FILE|ASSET]
                                      cut the speaker out of one main-track clip there, with an optional mega
                                      word and picture behind; downloads MODNet (about 26 MB) on first use
veecut clip freeze|reverse|ramp|steady|sound|follow [ITEM] [--at T]
                                      the clip tools (`derive`) on ITEM, or the main-track clip at T; one undo step.
                                      freeze --at T [--seconds S] holds the frame at T, 2 s by default;
                                      reverse [--sound] plays backwards, silent without --sound, and again forwards;
                                      ramp --curve fast-in|fast-out|slow-middle|fast-middle|pulse|none
                                      [--strength light|medium|strong] [--mute];
                                      steady [--strength light|medium|strong|none];
                                      sound puts the clip's sound on its own track; follow aims the crop at the
                                      person or the action. Ctrl-C stops and changes nothing
veecut beats [FILE|ASSET] [--snap [A-B]] [--mark [A-B]]
                                      tempo and beats of a song, by default the edit's music; --snap moves the cuts
                                      between A and B seconds to the nearest beat, --mark marks the beats
veecut agent "PROMPT" [--with opencode|claude|codex|antigravity|gemini|grok|qwen|hermes|omp|acp|<provider>] [--model M] [--effort E] [--no-fallback] [--log]
                                      runs the agent, by default the first connected one, then the other
                                      connected ones in order when it cannot work;
                                      the reply goes to stdout; each tool step, the agent's own error output
                                      and any switch go to stderr; --log adds the raw protocol lines;
                                      --json prints one document: agent, answer, switched, usage;
                                      with -p the prompt names that project and asks for -p on every
                                      veecut command, so the agent does not edit the newest project instead
veecut agent --models [--with AGENT]    list models and efforts of the connected agents; most query the CLI
veecut mcp                            MCP server on stdio (tools below)
veecut studio                         open the desktop editor
veecut fonts                          list caption and text fonts
```

MCP tools: `status`, `add`, `copy_project`, `relink` (search folders inside the workspace only), `edit`, `do`, `actions`, `ops`, `schema`, `render`, `frame`, `frames`, `transcript`,
`transcript_search`, `cut_phrase`, `captions`, `voices`, `say`, `note`, `style`, `undo`, `redo`, `skills_search`,
`skills_installed`, `skills_check`, `skills_apply`, `skills_new`, `find_footage`,
`fetch_footage`, `sources`, `cutout`, `verify_words`, `higgsfield_status`, `generate_models`,
`generate_quote`, `generate`, `generate_wait`. Generation requires `[higgsfield] agents_may_spend`
and the quoted `credits` the person accepted; `wait_seconds` defaults to 120 and must be 1
through 600. `add_to_project`
imports the result and optional `at` places it: `media` is image, video, song or sound. `say` and `edit`
take `credits` for a voice of Higgsfield; without it they answer with the price. All generation tools confine start
media to the workspace. `do` takes `request` (plain words) or `action`, either with `inputs`, plus `at`,
`dry_run` and `download` (the person agreed to the download it named); a request it does not fully
understand is an error that says why and what to send instead, or names the closest actions, and
changes nothing. `actions` returns the suggestions with real numbers, then the actions for this
kind of video. `prompts/list` and `prompts/get` offer ten starting requests. No MCP tool installs, adds, updates or removes a skill: outside content
stays a human action. `skills_new` with `from_project: true` accepts `only` as a
nonempty array of unique section names. Creation reports `parts_only` and `sections`.
`skills_installed` and `skills list --installed --json` also show `parts_only` and `sections`
for readable packs. A broken or incompatible look has `needs_check: true` instead.
Both support `query` (all words in name or description, case insensitive), `only` (one
declared section) and `mixes` (saved mixes only). The filters intersect. `only` and
`mixes` exclude agent-only skills and unreadable looks. Listing never sets a default for
Apply. Named checks and applies match a directory entry exactly before reading the pack;
they do not construct paths from caller text or inspect unrelated skill contents.
`skills_apply` takes an installed skill `name`, optional `project`,
`vars` (string values keyed by name), `slots` (ordered arrays of strings keyed by name),
`only` (one of the CLI section names, declared by the pack), and `dry_run` (defaults to `false`).
Image slot values can be project asset IDs or paths; new file paths must resolve inside the
workspace for MCP. Relative paths are from the project folder.
Messages are written for the command line. `mcp::for_tools` turns a command in them into the call that
does the same, and leaves what only the person can do in a terminal.
Dry runs return `triggers` (each with `on`, `template` and `firings` in seconds) and `ops` (count).
`edit` takes `skill`. `no_render: true` saves projects without exporting files. Use an
entry from `project_slugs` as the `project` of later calls. `status` separates `drafts`,
`sections` (numbered range tests) and `finals` (files named `-final`). Names do not imply
QA or approval. Earlier unlabelled ranges cannot be distinguished from full drafts by name.
`project` accepts the same selectors as CLI `-p`; `frame` and `frames`
also return the PNG as an image. `transcript_search` takes `phrase`; `cut_phrase` adds
optional 1-based `occurrence`. `captions` takes `mode`, `rebuild` and `keep_matching`.
`say` takes `text`, `voice`, `speed`, `at`, `captions` and `download`, which stands for the person's yes
to the size the refusal names. It has no way to save elsewhere, and no tool adds the person's own voice.
`edit` takes `script` and `download` the same way, with the voice's name in `voice`.
`edit` takes optional `motion` (`hold`, `push` or `glide`) for `explainer` only,
matching CLI `--motion`; omission keeps original recipe motion.
`veecut edit --kind documentary [--find]` builds the documentary edit; `--find` (MCP `edit` `find`)
sources footage for lines without `--broll` material from the licence-tracked providers.
`find_footage` takes `idea`, `images`, `videos`, `from` and `count` and returns the contact sheet as an
image; `fetch_footage` takes `item` and `role`; `sources` takes `flag`, `reason` and `credits` and has
no approve field, because approving is the user's decision; `cutout` takes `at`, `dur`, `outline`,
`mega` and `world`; `verify_words` takes `file` (a path or a name in `outbox/`) and returns the words
report only (`qa --words` on the command line adds the standard check). Both refuse
named section tests before transcription, since the expected words cover the full edit.
CLI and MCP share these defaults; explicit frame-sheet intervals are clamped to at least
0.1 seconds. MCP rejects unknown fields and reports missing required arguments.
Redo uses its own tool; `undo` rejects a `redo` argument.
The server reads stdin as bytes: a line that is not UTF-8 or not JSON gets `-32700` with a null
id and the session goes on. A batch gets one array of replies in order (nothing when it held
only notifications, one `-32600` for an empty array). A message that is not an object, an id
that is not a string, number or null, and an object without a string `method` get `-32600`.

## Evaluation harness (`veecut-eval`)

The unpublished harness depends on the engine, not the CLI or Studio. Its commands are
`baselines`, `run`, `ladder`, `recheck` and `report`; root and manifest overrides precede the command.
Filters select fixture IDs, kinds and lengths, with task and level filters for agent runs.
The fixture manifest remains outside git. No harness operation writes into fixture media.

Baselines run the matching engine recipe with rendering disabled and local CPU transcription.
Each has its own workspace, linked inbox, saved report, log and completion record under
`~/veecut-eval/work/baselines/<id>`. Completed baselines are reusable; incomplete attempts
remain available when retried. Each agent trial copies its baseline into `work/runs/`,
materializes independent inbox files and rebases project paths. Level 1 starts without a
project. Other levels use the same `agent::studio_prompt` as Studio.
Private task expectations, logs, answers and frozen before-state evidence live in
`results/artifacts/<run-id>/`, not in the agent workspace. Per-task setup must produce
a valid project that fails the requested check before dispatch; an unchanged baseline
cannot earn a pass. Visual setup preserves independent face truth while making the
drawn captions overlap the mouth, so the task requires a repair.

Tasks are code templates filled from manifest notes and frozen baseline evidence. Checks
cover kind/canvas/source identity, exact style changes, kept source ranges, timed assets,
kind-specific edits and caption/mouth geometry. Cue timestamps alone are not word timing.
Visual truth is disclosed as a detector-derived proxy; missing evidence fails as `check`.
Every check variant has passing and failing project tests.
Where faces were found, the pages captions are cut into and the role of a file are not compared, because
nobody sees them. The picture task looks at what is seen during each sentence, not at the number of clips.
A trial that another model answered than the one asked for is marked invalid.
Beats come from `derive::beats`, the list VeeCut cuts on and shows. A sped-up part is wrong when a word of
the frozen transcript lies in it, not when it is loud. The clips task starts from clips cut to 12 s, and
its words are those of the whole recording.
Unrelated-field comparisons tolerate numeric roundoff up to `1e-6` and ignore derived
main-track starts. Recipes can save float noise that later ops normalize; this must not
turn a correct edit into a check failure.

The runner calls `agent::run` with an explicit selection and a Stop watchdog: 600 seconds,
or 1,200 for level 1 on long fixtures, unless overridden. It records one JSONL row per trial
under `results/YYYY-MM-DD.jsonl`: fixture, kind, length, task, level, agent, model, effort,
trial, pass, check detail, seconds, input/output/cached tokens, reported cost, claimed
success and failure class. Logs and failing workspaces remain inspectable. Failure classes
are `model`, `app`, `environment` and `check`; classification includes supporting evidence.
Rows also carry `first_request_input_tokens` when reported, and the full parsed `Usage`
object under `evidence.usage`. First-request input is a separate measure, not additional spend.

Custom agent commands are refused because they override model selection. Free runs accept
the known free models; paid runs require `--allow-paid`. Screening runs 49 cells sequentially:
nine free models at their default variant on five tasks and four image-capable models on
the visual task. Existing cells are skipped; `--rerun` preserves earlier generations.
Ladders require two passes, trying a third trial on a split. Reports separate one-trial
screening outcomes from reliable rungs and show medians and failure evidence.

`ladder --rungs` filters before probing or running models. Its comma-separated selectors
accept case-insensitive providers `free`/`opencode`, `claude`, `codex`, or `MODEL[@EFFORT]`.
A model alone selects all its ladder efforts; `@default` selects no explicit effort.
Invalid selectors list valid rung IDs, and paid selections without `--allow-paid` fail
before any run. Omitting `--rungs` keeps the default ladder.

Each selected free model receives at most one small real availability request through
`agent::run` per batch, just before its first trial. `--probe-timeout` is 20 seconds by
default (range 5 to 600). Environment failures, quota/model availability errors or a
deadline without a reply defer the rung. A reported exhausted free allowance defers all
remaining selected free rungs without more probes; unavailable-model errors and timeouts
stay per model. Only that probe's own output is read, never OpenCode's shared log; paid
models are not probed. Deferrals go to `results/deferred/YYYY-MM-DD.jsonl` with the reason,
probe duration, workspace and log tail. They are not trial rows and do not affect
reliability, recommendations or result totals. Paid escalation waits while a selected free
rung for that task is deferred. A paid-only `--rungs` selection skips free probes entirely.

`report` lists open deferrals under "Deferred rungs (not model trials)". Rerun the same
command to retry. A newer real attempt for the same fixture/task/agent/model/effort clears
the open deferral; previous evidence remains on disk.

`recheck` evaluates retained artifacts without a model call, appending a linked row with
`rechecked = true` and an incremented generation. It preserves source-run costs rather
than counting them as new spend. Reports and reliability calculations identify the original
attempt so an offline recheck cannot become an independent second trial. Runs that read
private checker expectations keep `invalid = true` across rechecks and require live reruns.

## The built-in skill

`crates/veecut-engine/skill/` holds the agent skill copied into every workspace by
`veecut init`: `SKILL.md` (router), `workflows/<kind>.md` (one per `VideoKind::slug()`) and
`reference/{editor-api,notes-and-rules,style-setup,sourcing,sound,skills}.md`. `skills.md` tells
agents how to turn any skill into a look pack. The workspace embeds `skill/looks/` packs as
`veecut-arcade`, `veecut-editorial`, `veecut-skylight` and `veecut-graphite` with `include_str!`.
Archive Cutout and Eyeshine are first-party add-ons in `looks/`, installed separately.
`veecut init` rewrites the built-ins in both skill roots. All workflow and reference paths resolve
relative to the loaded `SKILL.md` directory
(`.agents/skills/veecut/` or `.claude/skills/veecut/`), never the workspace root.

## Packages

`Package macOS` and `Package Windows` build a ZIP and its `.sha256` file on each push to `main`
and each `v*` tag. Every action in `.github/workflows/` is pinned to a commit. On a tag,
`publish.yml` checks the checksum, attests which commit and workflow built the ZIP, and adds both
files to the release. It is the only job that may write or sign, and it never replaces a published
file. When GitHub has no Mac free for the build, `retry.yml` starts it again, up to three times.

Each ZIP holds `LICENSE` and `THIRD_PARTY_NOTICES`. `scripts/third-party-notices.py` writes the
notices while packaging, so they match the locked dependencies: CREDITS.md, the licence files
beside the built-in fonts, model, sounds and looks, and the licence texts of every crate linked on
macOS or Windows. It fails when one of those has no licence text or a crate has a licence outside
its list; CI runs it on every pull request. `scripts/licenses/` holds the texts of crates that are
published without one.

## Windows

CI runs every test on Windows (x64) as well as macOS and Ubuntu. Where Windows differs:

- Agents run in a Job Object that kills every process in it when Stop terminates the job or its
  last handle closes. `launch` starts the agent suspended and resumes it only after it joins the
  job, so it cannot start a helper outside the job.
- Program lookup tries `.exe`, `.cmd` and `.bat` before the bare name. npm installs agents
  (Codex, Gemini CLI, OpenCode) as `.cmd` shims, and cmd.exe refuses a multi-line prompt, so
  `launch` reads the shim's last line and runs what it runs: the shim's `node.exe` (or `node`
  from the PATH) with the script, or the native binary.
- Studio's Connect button opens `connect.cmd`: delayed expansion off, code page 65001, the
  `veecut.exe` path in double quotes with `%` doubled, then `pause` so the result stays readable.
- `render` compares files by volume serial number and file index instead of device and inode.
  Export flushes its temp file through a handle opened for writing, which Windows requires.
- The CLI's `resolved` looks up only names, never a bare prefix: `\\?\C:` opens the volume
  device, not a folder, and fails with "Incorrect function".
- Skill notes write file paths with `/` on every system.

## Credits

See [CREDITS.md](../CREDITS.md). Code ideas come from free247editor and Herk Edit Kit (MIT),
editor ideas from OpenCut (MIT, name and logo excluded), workflow ideas from the projects in
awesome-claude-video-skills (list CC0; each project under its own license), the documentary
edit's ideas and measurements from NextPhase Editor V1 (no code, text, tokens or sounds copied),
and the arcade and editorial looks' timings, sizes and colours from Jad M.H's Arcade Motion
Graphics and Motion Graphics V3 (no licence, so nothing copied). The sticker pictures are Microsoft's
Fluent Emoji (MIT). Skylight, Graphite, Archive Cutout and Eyeshine adapt styles from Final Phase's
MIT skills. Bundled fonts such as Press Start
2P, DM Sans, Plus Jakarta Sans and Kaushan Script come from upstream Google Fonts under the OFL.
The cut-out model is MODNet (Apache-2.0), downloaded on first use.
