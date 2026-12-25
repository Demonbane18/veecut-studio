# Higgsfield pictures, video, songs, sounds and voices

Use Higgsfield when an edit needs missing visuals, B-roll or an explainer's pictures. Check the user's own media and free, licensed footage first. Prefer a generated picture with VeeCut's Rust-rendered Push/Glide or keyed motion when it can tell the story. The default picture model has quoted 0.75 credits per image; the default draft video has quoted 15 credits for 5 seconds. Prices change: always get a current quote. CLI generations spend plan credits even on an unlimited plan.

Songs and sounds: `veecut do "add calm music"`, `music`, the sound kit and `find_footage` are free, so offer a generated one only when the user wants something about their own topic, or nothing free fits. A song quoted 2.9 credits for 20 seconds and 8.7 for a minute, a sound about 0.5 a second. You cannot hear the result: ask the user to listen.

## Permission and sign-in

The user connects it in Studio's Connections window or runs `veecut connect higgsfield` in their own terminal. Until then every Higgsfield tool refuses, prices included, and nothing is sent. `higgsfield_status` reports readiness, plan and credits, or `not_connected`. Do not sign in, sign out, change the billing workspace or install the CLI for them. VeeCut calls the official Higgsfield CLI and never reads its sign-in token. Never ask for passwords or tokens, read credential files, or run `higgsfield auth token`.

**A start image is uploaded to Higgsfield even when checking the price.** Tell the human which file will be sent and get permission before calling either `generate_quote` or `generate` with `start_image`. MCP accepts only a picture or video inside this workspace after following symlinks. Never copy a private file into the workspace to bypass that rule. `params` cannot carry media paths, reference lists, upload IDs or `@file` inputs; use only `start_image` for uploaded media. No other uploads or publishing are permitted.
MCP holds a private snapshot of the approved file during each request, so changing the original while the CLI runs cannot redirect that upload.

## Quote, approve, generate

1. Call `higgsfield_status`. If it is not ready, tell the user how to connect; do not handle credentials. `agents_may_spend` says whether you may create paid jobs. It is false unless the user turned it on.
2. Call `generate_models` with `media` as `image`, `video`, `song` or `sound` when choosing a model. Add `model` to get its parameter schema. Use scalar parameter values as strings; never invent flags.
3. Call `generate_quote` with `media`, `prompt`, optional `model`, `params`, `project` and an approved `start_image`. With no model, images use `gpt_image_2_6`; video uses `seedance_2_5` with `draft=true`, `duration=5` and `resolution=720p`. A start image selects `mode=omni_reference`. A song uses `elevenlabs_music_v2_5`, as long as the project and without singing (`params` `duration`, `force_instrumental=false`, `lyrics`); a sound uses `mirelo_text_to_sfx_2`, 3 seconds. The selected/current project's canvas supplies the shape; generation also works before any project exists.
4. Tell the human the exact quoted credits and what they buy. When `agents_may_spend` is false, stop here: they generate it in Studio's Media > Generate or with `veecut generate` in their own terminal, and you go on with the imported file. Otherwise wait for their approval. A quote is not permission to spend. For several visuals, show the total and get approval for that scope.
5. Call `generate` with the same inputs and the accepted `credits`. It checks a fresh quote before creating a job. A price change or spending-limit error requires a new decision; do not increase the accepted amount or change limits yourself.
6. A `done` response gives `path`, `job_id`, `credits` and `media`. `add_to_project=true` also imports it into Files and returns `asset`; optional `at` places a picture or video on B-roll and a sound on its own track at those timeline seconds, and lays a song under the whole edit in place of its music. Omit `at` for import only. Without `add_to_project`, the result stays in `footage/` for later import or an explainer's ordered `broll` inputs.
7. A `running` response means the paid job already exists. Call `generate_wait` with its `job_id`, not `generate` again. Repeat `add_to_project` and `at` if you want the completed result imported or placed. `project` defaults to the job's recorded project when importing, or the current project if none was recorded. Waiting does not create another job or charge again.

`wait_seconds` is an integer from 1 to 600, default 120, on both `generate` and `generate_wait`. A timeout stops waiting; the server job keeps running and stays resumable. Jobs and their history are saved in `.veecut/higgsfield-jobs.json`.
Placement must fit within the 24-hour timeline, including the known clip duration (3 seconds for a picture). If an interrupted creation cannot be recovered unambiguously, ask the human to run `veecut generate jobs --reconcile`; never clear its record or create a replacement yourself.

Example without an upload or import:

```json
{"media":"image","prompt":"An illustrated rainwater cycle, no text"}
```

Pass this to `generate_quote`. Once the human accepts the returned price, add `credits` with that exact value and call `generate`. Do not treat example prices as quotes.

For command-line use, `veecut generate picture --prompt "..." --cost` checks a price; `veecut generate video --prompt "..." --cost` checks a draft video. `--image PATH` uploads that file, including with `--cost`. Only after the human approves, and only when agents may spend, repeat the command without `--cost` and with `--yes`; otherwise it refuses. `veecut generate wait JOB_ID` resumes a job and `veecut generate jobs` lists history. CLI `--add` places the result on B-roll; MCP uses `add_to_project` for import and `at` for placement.

## Limits and labels

The default limits are 40 credits per job and 200 credits over a rolling 24 hours, across workspaces. The human can change them behind the gear of Media > Generate in Studio, or in `[higgsfield]` in `~/.veecut/config.toml` (`max_credits_per_job`, `max_credits_per_day`), and lets agents spend within them with "Agents may spend credits" in Studio's Connections window or `agents_may_spend = true` there. Never edit that file yourself, split a job or switch workspaces to evade a limit.

Keep the generated file's `.source.json` sidecar. Import through VeeCut so Sources and credits retain the Higgsfield model, prompt, job and licence. Call the result AI-generated; never present it as documentary evidence or a real recording. Tell the human to use the platform's AI disclosure for realistic generated content when publishing. No automatic publishing.
