# VeeCut Studio

VeeCut Studio is an open-source AI video editor written in Rust. You put a recording in a folder and ask a coding agent to "edit this". The agent runs the `veecut` command, which cuts, frames, captions and mixes the video with a recipe for that kind of video and renders a draft. You give notes in plain words, in English, Tagalog or Taglish, and get the next draft. A desktop editor opens the same project when you want to change something by hand. [Why VeeCut](docs/why.md) explains how this differs from a normal editor, an agent running ffmpeg and agent-first editors in the cloud, and what VeeCut does not do yet.

## What it does

- Coding agents and the desktop editor share one timeline, saved as a project file on your computer. The command line, the MCP server, the editor and agents all change it through the same Editor API, so every change can be undone.
- Built-in recipes for ten kinds of video (table below) decide by rule where to cut, when to punch in, where captions go and how loud the music sits, so the first cut needs no agent or language model. Most rules come from Herk Edit Kit's editing playbook; the documentary edit follows NextPhase Editor V1's published measurements.
- It is built for free models. Because the recipes do the heavy work, a small free model such as Hy4 flash Free in OpenCode only has to run a command, read the result and pass on your notes. If your agent cannot run, a fallback agent you choose can take over.
- Notes you repeat become rules in `my-rules.md`, so you do not have to say them twice.
- A skills catalog synced from [awesome-claude-video-skills](https://github.com/zhuyansen/awesome-claude-video-skills) lists community video skills by kind of video. It refreshes itself every 24 hours, and installed skills graded SAFE update with it. `veecut skills sync` and `veecut skills update` do the same by hand.
- You can add any video skill from a folder, a `.zip` or `.tar.gz`, GitHub, a Google Drive file or public folder link, or an https link. VeeCut never runs the scripts inside a skill. A skill that carries a `veecut.toml` look pack restyles a project with VeeCut's own renderer, and four looks come built in.
- Video, pictures and sound are processed on your computer. Rust draws the picture (cuts, zooms, reframing, color, text, captions, transitions); ffmpeg only decodes, encodes and filters audio, so any ffmpeg build works, including ones without libass or drawtext. Audio leaves your computer only if you add a Groq key for transcription, and a coding agent sends your prompt and what it reads, including any frame you share, to its model provider.
- Text and captions stay readable: when the footage behind them would make them hard to read, VeeCut puts a dark or light scrim behind them. Your colors are never changed.

## Install

VeeCut is tested on macOS (Apple Silicon, arm64). CI builds it and runs every test on macOS, Ubuntu and Windows (x64). On Windows 10 x64, the v0.1.0 package passed Studio playback, CLI trim with Undo/Redo, and 720p MP4 export. Live coding-agent edits and Whisper transcription remain unverified on Windows.

### Install with a coding agent

Open Claude Code, Codex or OpenCode in any folder on your Mac and paste this prompt. The agent installs the app, checks it and tells you how to start.

```text
Install VeeCut Studio (https://github.com/Demonbane18/veecut-studio) on this Mac for me.

1. CHECK. Confirm this is an Apple Silicon Mac (uname -m says arm64). If it isn't, stop and tell me
   the prebuilt app won't run here; offer the source build in step 3 instead.
2. FFMPEG. Run `ffmpeg -version` and `ffprobe -version`. If either is missing, install it with
   `brew install ffmpeg`. If Homebrew isn't installed, tell me how to install it and wait for me.
3. GET THE APP, first option that works:
   a. If a release includes veecut-macos-arm64.zip, download it from
      https://github.com/Demonbane18/veecut-studio/releases
      (or `gh release download <tag> -R Demonbane18/veecut-studio -p "veecut-macos-arm64.zip*"`).
      If veecut-macos-arm64.zip.sha256 is there too, check the ZIP with `shasum -a 256 -c`.
   b. If the macOS ZIP is missing and the GitHub CLI is signed in, download the `veecut-macos-arm64` artifact
      from the newest successful "Package macOS" run on main
      (`gh run list -R Demonbane18/veecut-studio -w package-macos.yml -b main -s success -L 1`,
      then `gh run download <id> -R Demonbane18/veecut-studio`).
   c. Otherwise build from source: install Rust 1.95 or newer with rustup and CMake with Homebrew,
      then `git clone https://github.com/Demonbane18/veecut-studio` and
      `cargo install --path crates/veecut --locked`. That gives the `veecut` command; the app is
      `veecut studio`.
4. INSTALL. Unzip into a new temporary folder. The app is ad-hoc signed, not notarized, so clear
   quarantine on just these two files: `xattr -dr com.apple.quarantine "VeeCut Studio.app" veecut`.
   Move "VeeCut Studio.app" to ~/Applications and copy `veecut` to ~/.local/bin (create it and add
   it to my PATH in my shell profile if it isn't there). Ask me before anything that needs my
   password.
5. CHECK IT. Run `veecut --version` and `veecut doctor`, and tell me in plain words what is ready
   and what is missing (transcription downloads a model the first time I edit).
6. OPEN IT. Run `open ~/Applications/"VeeCut Studio.app"`. It makes the workspace ~/Movies/VeeCut on
   first launch. Tell me to put a video in ~/Movies/VeeCut/inbox, choose it under New edit and press
   Auto-edit, or to say "edit this" to my coding agent in that folder.

Rules: change nothing outside ~/Applications, ~/.local/bin, ~/Movies/VeeCut, the temporary folder
and the tools above. Never run scripts that come inside skills or style packs; VeeCut doesn't need
them. Don't post, publish or upload anything.
```

### Download for Apple Silicon

[Download the macOS Apple Silicon ZIP](https://github.com/Demonbane18/veecut-studio/releases/download/v0.1.0/veecut-macos-arm64.zip) from [VeeCut Studio v0.1.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.1.0). The public ZIP includes the app and CLI. For development builds, sign in to GitHub and download the `veecut-macos-arm64` artifact from a successful [Package macOS run](https://github.com/Demonbane18/veecut-studio/actions/workflows/package-macos.yml?query=branch%3Amain) on `main`.

Want the newest features? The [v0.2.0 pre-release](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.2.0) has everything since v0.1.0 (guided first edit, styles you can mix part by part, drag and drop, Higgsfield, faster export). It passes CI on macOS, Ubuntu and Windows and was tried by hand on a Mac.

1. Install FFmpeg and ffprobe with `brew install ffmpeg`.
2. Unzip the package, move `VeeCut Studio.app` to Applications, and open it. The app uses `~/Movies/VeeCut` as its workspace.
3. To use the CLI, run `./veecut --help` from the extracted folder or put `veecut` on your `PATH`. You don't need Rust to run the app or the CLI.

The v0.1.0 arm64 CLI passed a synthetic 1080p MP4 export on an Apple Silicon Mac mini. The exported video decoded to 120 frames. Desktop launch and live agent edits remain unverified.

The app is ad-hoc signed and not notarized. If macOS blocks it, right-click it in Finder and choose **Open** where available, or use **Open Anyway** in **System Settings > Privacy & Security**. If you trust the download, you can also clear quarantine from the extracted files before moving them:

```sh
xattr -dr com.apple.quarantine "VeeCut Studio.app" veecut
```

### Install from source

Install Rust 1.95 or newer, FFmpeg and ffprobe on your `PATH`, and CMake and a C++ compiler for local transcription. On Ubuntu, install `clang`, `libclang-dev`, `pkg-config` and `libasound2-dev` as well.

```
git clone https://github.com/Demonbane18/veecut-studio
cd veecut-studio
cargo install --path crates/veecut --locked
```

To build without local transcription (no CMake or C++ compiler needed), use `cargo install --path crates/veecut --locked --no-default-features --features studio`. Transcription then needs a free Groq key.

To see where render time goes, set `VEECUT_TIMINGS=1`. `veecut render` then prints one line per export stage (audio, video, post) to stderr, and the video line splits out the time spent waiting for decoders, compositing and waiting for the encoder. `cargo test -p veecut-engine --no-default-features --release -j 4 -- --ignored compose_bench --nocapture` composes 60 frames of a generated still at 1080p and 2160p with one feature on at a time. It prints milliseconds per frame and a hash of the frames, so a speed change that moves a pixel shows up as a new hash.

Crop and zoom resizing uses parallel workers without changing the filter. The [render architecture](docs/architecture.md#render) records a repeatable 20-second synthetic benchmark, before/after timings, memory use and pixel-identity checks.

### Windows

[Download the Windows x64 ZIP](https://github.com/Demonbane18/veecut-studio/releases/download/v0.1.0/veecut-windows-x64.zip) ([release notes](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.1.0) and [SHA-256 checksum](https://github.com/Demonbane18/veecut-studio/releases/download/v0.1.0/veecut-windows-x64.zip.sha256)). Extract it and run `veecut.exe`. The prebuilt ZIP requires neither a GitHub sign-in nor Rust. The executable is unsigned, so SmartScreen may warn the first time you run it.

The [v0.2.0 pre-release](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.2.0) has a newer Windows ZIP with its checksum. It passes CI on Windows but has not been tried by hand on a Windows PC yet.

For development builds, sign in to GitHub and download the `veecut-windows-x64` artifact from a successful [Package Windows run](https://github.com/Demonbane18/veecut-studio/actions/workflows/package-windows.yml?query=branch%3Amain) on `main`.

To build from source instead, install Rust 1.95 or newer, Visual Studio Build Tools with the C++ workload, CMake, and LLVM (bindgen uses its clang to build local transcription), then run the `cargo install` command above. If the build can't find clang, set `LIBCLANG_PATH` to LLVM's `bin` folder.

FFmpeg and ffprobe are required. Install them with `winget install Gyan.FFmpeg`, then open a new terminal so they are on your `PATH`. Run `.\veecut.exe doctor` from the extracted folder or `veecut doctor` if VeeCut is on your `PATH`. For npm-installed coding agents, VeeCut resolves Windows `.cmd` shims to the underlying executable.

### Check a download

Releases after v0.2.0 have a SHA-256 file for each ZIP and a signed record of the commit and workflow that built it. Download the ZIP and its `.sha256` file into one folder, then run these there. The second needs the [GitHub CLI](https://cli.github.com).

```sh
shasum -a 256 -c veecut-macos-arm64.zip.sha256   # Windows: compare it with Get-FileHash veecut-windows-x64.zip
gh attestation verify veecut-macos-arm64.zip --repo Demonbane18/veecut-studio
```

Those ZIPs also hold `THIRD_PARTY_NOTICES`, the licences of everything built into VeeCut.

## Quick start

```
mkdir my-videos && cd my-videos
veecut init                 # inbox/, outbox/, your style and rules, the agent skill
cp ~/Movies/take1.mp4 inbox/
veecut edit                 # edits the newest video in inbox/ and renders outbox/<slug>-v1.mp4
veecut studio               # opens the desktop editor on the same projects
```

To review before exporting, use `veecut edit --no-render`. It saves the timeline and prints a preview command for each project. For a numbered draft, run `veecut render -p SLUG`. All shapes and section tests share one version sequence. `veecut status -p SLUG` lists drafts, sections and named finals separately.

Use `veecut render -p SLUG --range 2-5` to test three seconds. Add `--final` to check final quality without replacing your delivery. The test gets its own `-section.mp4`. If you use `--out`, choose a new file, not an outbox draft or final name. For a **full video**, `--out` and `--final` can still replace an earlier file.

`veecut doctor` checks ffmpeg, transcription, agent readiness and the skills catalog. Claude Code and Codex checks distinguish signed-out accounts from broken configuration. Checks do not change your settings.

VeeCut uses an agent only after you connect it, or name it with `--with` for one run. `veecut connect claude` (or `opencode`, `codex`, `antigravity`, `gemini`, `hermes`, `omp`) checks that agent and runs its own sign-in in your terminal when it is signed out; from then on VeeCut may use it. `veecut connect` alone lists what is connected, and `veecut disconnect claude` stops using one without touching its sign-in. VeeCut never runs an installer. Studio has the same choices under **Connections**.

`veecut edit --kind tutorial` (or any kind below) picks another recipe.

Transcription runs locally with whisper.cpp; the first run downloads a model to `~/.veecut/models`. For faster transcription, connect Groq in Studio's **Connections** window, or put a free key from https://console.groq.com/keys in the workspace `.env` as `GROQ_API_KEY=...`. With the key there, audio is uploaded to Groq. A key that is only in your environment is not used.

Workspace `.env` accepts only `GROQ_API_KEY`, `PEXELS_API_KEY`, `GITHUB_TOKEN`,
`PIXABAY_API_KEY` and `FREESOUND_API_KEY`. The last two are kept for compatibility;
this build does not use them. Existing process values, including empty ones, win.
Every other parsed key is ignored with a warning naming the key, never its value.
Set `VEECUT_HOME`, `VEECUT_HIGGSFIELD`, executable paths and other process settings
in your shell before starting VeeCut, not in a workspace `.env`.

## Using it with a coding agent

`veecut init` copies the VeeCut skill into `.agents/skills/veecut/` and `.claude/skills/veecut/`, writes `AGENTS.md`, `CLAUDE.md` and `GEMINI.md` so agents use it, and registers `veecut mcp` as an MCP server where each agent looks for one: `.mcp.json` (Claude Code, Qwen Code), `.codex/config.toml` (Codex), `.gemini/settings.json` (Gemini CLI), `opencode.json` (OpenCode), `.grok/config.toml` (Grok) and `.pi/mcp.json` (pi). VeeCut owns one block or one entry in each of these files and keeps everything else you wrote. Your agent still asks you to trust the folder or approve the server; VeeCut never answers that for you. `veecut connect` shows the state of these files, and [docs/harnesses.md](docs/harnesses.md) lists which agent reads which file and what was checked against the real CLI. Workflow and reference paths are relative to the loaded `SKILL.md` directory, never the workspace root.

### Edit for $0

OpenCode with a free model (no account needed):

1. Run `veecut init` in your videos folder and put a recording in `inbox/`.
2. Run `opencode` in that folder.
3. Type `/models`, type `free` and pick Hy4 flash Free (or another free model).
4. Say "edit this" (or "edit mo to"). Then give notes: "bigger captions", "cut the part where I cough", "ok na".

OpenCode's free models change. On 2026-11-24 the free list had Hy4 flash Free, DeepSeek V4.1 Flash Free, MiMo-V2.6-Flash Free, Nemotron 3.5 Super VL and Lightning Free, Beam Free, Flint 40B Free, Tidepool Alpha Free, Iceman Free and Big Pickle; GLM 5.3 Flash Free had been removed. Big Pickle, Flint 40B, Tidepool Alpha, Iceman and the NVIDIA Nemotron models may keep your prompts or use them for training ([OpenCode's privacy notes](https://opencode.ai/docs/console/models#privacy)); Hy4 flash Free and DeepSeek V4.1 Flash Free are zero-retention. Free models have a usage limit that OpenCode doesn't publish; when it runs out, VeeCut stops the run and says so. `veecut doctor` reports when your OpenCode model is no longer in `opencode models`.

If a run ends with "OpenCode is not signed in, or its saved sign-in was rejected" and OpenCode said "Invalid credential", OpenCode has an old OpenCode Console key stored. Run `opencode auth list`, then `opencode auth logout` for that provider, or sign in again with `veecut connect opencode --login`.

Antigravity CLI with a free Google account: [install Antigravity CLI](https://antigravity.google/download) and run `veecut connect antigravity` (or `agy` once) to sign in. Then connect Antigravity in Studio's **Connections** window or run `veecut agent "edit this" --with antigravity` in the workspace. VeeCut allows `veecut` commands for its own Antigravity runs and leaves `~/.gemini/antigravity-cli/settings.json` alone; your saved rules still apply. If the agent tries another shell command that no rule allows, Antigravity ends the run and VeeCut reports the command. VeeCut defaults to Gemini 4 Hydrogen (Medium), which has a [weekly quota on the free plan](https://antigravity.google/pricing).

### Other agents

Claude Code: run `claude` in the workspace and say "edit this". It reads `CLAUDE.md` and the skill in `.claude/skills/veecut/`.

Codex: run `codex` in the workspace and say "edit this". It reads `AGENTS.md`, which points at the skill in `.agents/skills/veecut/`. Codex runs commands in a macOS sandbox that blocks the GPU, so inside Codex VeeCut transcribes on the CPU (slower, same result).

Gemini CLI is the older route. Google [announced the move to Antigravity in May 2026](https://developers.googleblog.com/an-important-update-transitioning-gemini-cli-to-antigravity-cli/) and ended Gemini CLI access for AI Pro and Ultra subscribers and free individual Code Assist users on June 18. If you still have Gemini CLI access, run `gemini` in the workspace. It reads `GEMINI.md`, which imports `AGENTS.md`.

oh-my-pi: install it with `bun install -g @oh-my-pi/pi-coding-agent` and sign in with `omp login`. Then connect oh-my-pi in Studio's **Connections** window or run `veecut agent "edit this" --with omp`. VeeCut talks to it over the [Agent Client Protocol](https://agentclientprotocol.com/protocol/v1/overview.md) (`omp acp`) and gives it VeeCut's tools for that session. omp keeps its own settings, skills and providers, and `--model` takes any model ID omp knows. VeeCut cannot check omp's sign-in; the first run shows it.

Hermes Agent: pick its provider with `hermes model`, then connect it in Studio's **Connections** window or run `veecut connect hermes`. VeeCut talks to it over ACP (`hermes acp`). ACP support is a separate part of Hermes; when it is missing, the check shows the command that adds it. Hermes keeps its own tools and rules, and VeeCut cannot check its provider before a run starts.

Any other agent that speaks ACP over stdio can run the same way. Put its command in `~/.veecut/config.toml` and use `--with acp`:

```toml
[agent]
acp = ["opencode", "acp"]
```

To hand a request to an agent without opening it, run `veecut agent "edit this"`. It uses the agent your notes go to: the first one you connected, until you choose another. Use `--with claude`, `--with codex`, `--with opencode`, `--with antigravity`, `--with gemini`, `--with hermes`, `--with omp` or `--with acp` to pick one for this run. The reply prints as it arrives, and each step the agent takes (reading the project, running `veecut ops`, rendering) prints as one line on stderr. Add `--log` to see everything the agent prints. When an agent cannot work, the error says why and what to do: not installed, not signed in, at a usage limit, or without its model.

To let another agent take over in those cases, list fallback agents in `~/.veecut/config.toml`, or tick connected ones under "If it can't run" in Studio's Agent tab:

```toml
[agent]
fallback = ["codex", "opencode"]
```

The next agent starts only when the one before could not work and the project is unchanged, so no edit is made twice. It runs with its own saved model, which may cost money, and receives the same request, including a frame you shared. `--no-fallback` runs only the chosen agent. Fallback is off until you set it.

Choose a model and effort for one run:

```sh
veecut agent "bigger captions" --with opencode --model opencode/hy4-flash-free --effort high
veecut agent "bigger captions" --with claude --model haiku --effort low
veecut agent "bigger captions" --with codex --model gpt-5.6-luna --effort low
veecut agent "bigger captions" --with antigravity --effort high
veecut agent "bigger captions" --with gemini --model gemini-2.5-flash
veecut agent --models --with opencode
```

`--models` without `--with` lists every agent. Codex, OpenCode and Antigravity query their
installed CLIs for models. For Codex, `veecut agent --models --with codex` uses the visible
IDs in `codex debug models`. An external chat's model list can differ. In Studio, **Advanced**
accepts an exact custom ID. Studio warns if Codex didn't list it and never substitutes a
different version. If discovery fails, VeeCut shows built-in suggestions. `--model default`
uses a free model that keeps no prompts for OpenCode (Hy4 flash Free, else DeepSeek V4.1 Flash
Free), Gemini 4 Hydrogen (Medium) for Antigravity, and the CLI's
choice for other agents. `--effort default` uses the CLI's effort for that model; Gemini CLI
has no effort flag. Antigravity reports tokens, not account plan or actual charges.
Reported first-request input counts the first model request's input, including cache reads
and writes once. It is separate from cumulative run tokens and stays unknown when unreported.

Studio saves model and effort choices per agent in `~/.veecut/config.toml`:

```toml
[agent.selection.opencode]
model = "opencode/hy4-flash-free"
effort = "high"

[agent.selection.claude]
model = "haiku"
effort = "low"
```

Omit `effort` to use the agent's default. If OpenCode retires your saved model, VeeCut asks you to
pick another and never switches by itself. Custom command overrides take precedence and run as written.

VeeCut-started runs keep workspace instructions and skills while suppressing unrelated
user context where each CLI supports it. Existing OAuth sign-ins stay intact; VeeCut does
not rewrite global agent settings. Claude and Codex skip user settings/config while explicitly
registering VeeCut MCP; Codex omits the global skill catalog. OpenCode uses a workspace-local
config location with workspace skills and VeeCut MCP, leaving sign-in data untouched.
User-configured model and provider defaults may not apply. Antigravity keeps global settings
and gets `command(veecut)` allowed for that run only. See [per-run context limits](docs/architecture.md#per-run-agent-context)
for details. These restrictions do not change an agent you start yourself.

Claude's `ultracode` effort enables its workflow planner, uses `max` effort and allows
`Workflow` in headless mode. This is the most expensive choice, roughly five times the
tokens of a normal run, and requires a model that supports `xhigh`.

Ctrl+C stops the agent and its inherited helpers. No project change is rolled back; saved
edits remain undoable.

When OpenCode reports an exhausted free allowance or an unavailable model, VeeCut stops
the run and shows the provider problem. Free access can take a day or more to return.
Errors that OpenCode writes only to its private log cannot trigger this early stop;
the evaluation harness still enforces its deadline.

## Cutting a phrase

In Studio, open **Captions > Find speech** (Cmd+Shift+F on a Mac, Ctrl+Shift+F elsewhere).
Browse the lines left in the edit, or search for whole words. For multiple recordings, pick
one above the search field. Select a line or press Enter to go through matches. Shift+Enter
goes back. The blue band on the timeline shows the exact part you chose.

- **Play line** includes a little sound on either side and stops automatically.
- **Cut…** shows the time you'll remove from every track. Confirm with **Cut this part**.
  Undo brings it back. To change only the lettering, use **Caption settings** instead.
- **Ask agent** pins the recording and quotes that line at its timeline time. Type your
  request and check it before sending. Nothing is sent when you select the line.

From the terminal, search the project's first transcript:

```sh
veecut transcript-search "the words to remove" -p SLUG --json
veecut cut-phrase "the words to remove" -p SLUG
```

Search matches whole spoken words, ignoring case and punctuation. It reports source and
timeline start/end times to millisecond precision; `veecut transcript` also reports sentence
ranges. If wording occurs more than once, choose the 1-based `--occurrence N`.
Without a selection, an ambiguous cut refuses to change the project.
Cuts use the transcript's word timings and can be undone with `veecut undo`.

After duplicating or reordering spoken clips, choose **Captions → Caption settings →
Rebuild from transcript**. Compare the current pages with the proposed words and times.
When a page starts and ends at the same time in both lists, **Keep** preserves its current
words, word timing and emphasis. **Keep all matching** does this for every eligible page.
**Rebuild captions** replaces the rest of the first caption track, including manual edits.
**Cancel** leaves everything alone. Undo restores the previous pages.

`veecut captions --rebuild -p SLUG` rebuilds the first caption track without a review and
says how many pages were added, removed, retimed or reworded. Add `--keep-matching` to keep
the current words wherever a page still starts and ends at the same time, like **Keep all
matching**. Use `veecut undo -p SLUG` to restore the previous pages.

CLI `-p` and MCP `project` accept a slug, project folder or `project.json` path. The name
alone (`-p my-edit` for `my-edit-2026-12-11`) works when only one project carries it. Omit the
selector to use the most recently changed project. CLI `-p` works before or after the
subcommand; an existing project path can find its workspace from outside it. An explicit
`--workspace` takes precedence, and MCP stays in its server workspace. Paths cannot escape
the selected workspace. MCP exposes `transcript_search` and `cut_phrase` with `phrase`,
plus optional `occurrence` for the cut.

## The desktop editor

`veecut studio` opens the editor on the workspace; `veecut studio -p PROJECT` opens one project. The welcome screen lists your projects and inbox videos. Under New edit, pick a name, a kind of video, a Shape and a source file, then choose Auto-edit (runs the recipe and opens the result, without rendering) or Edit by hand instead. Cancel during Auto-edit keeps the chosen file. A file without the picture or sound that kind needs is refused before Auto-edit starts.

With a project open:

- The top bar has the project's name and shape, Undo, Redo, **Ask agent** and **Export**. Ask agent opens the Agent tab; while an agent works it says so.
- **Connections**, in the status bar and on the welcome screen, holds the agents and services VeeCut may use. Nothing is connected at first, and you can edit without any of them. **Connect** shows what each one gets, what it may do and what it costs; nothing starts until you agree. If something is missing or signed out, the card says what to do, and **Disconnect** stops VeeCut using it without signing you out.
- On a connected agent's card, **Use VeeCut in any folder** shows the entry that lets the agent find VeeCut wherever you start it, then adds or removes it, or lets you copy it.
- The left panel has Media, Text, Captions, Styles and Audio. In **Media > Files**, search filenames or Higgsfield prompts. Drag a thumbnail or filename onto a track, or use **Add at playhead**. A sound shorter than a second reads "under 1 s".
- The preview clock shows hundredths. Type a time like `0:04.25` or a frame time like `00:00:04:08` to jump there.
- Pause to check fine detail on high-resolution screens. Changes to color, framing or caption style can reuse the last sound mix, so you don't have to wait for it again.
- The inspector on the right edits the selected item, or the project when nothing is selected. A caption is one text line. Video kind does not re-cut the video. The picture's proportions are Shape.
- When **Cover** crops a shot, the inspector shows the source with the part you keep outlined. Click the subject to reframe, or choose **Fit whole shot** to keep the edges with bars and clear the camera move and zooms.
- **Camera move** pushes in, pulls back, pans or tilts. Reverse a move, adjust its start and end, or turn easing off for constant speed. These controls work on pictures and video. The transition picker lets you set the length in frames and **Play cut** from just before the change.
- With **Reduce motion** on in your system settings (**Animation effects** off on Windows), nothing in the editor slides or fades.
- The timeline at the bottom has the magnetic main track, overlay, text, caption and audio tracks, with waveforms and snapping. Pinch, or hold Cmd/Ctrl and scroll, to zoom around the pointer. Main clips are labelled with the words under them. Right-click a clip to split, duplicate or delete it. D selects the clip under the playhead. Shift-click adds to the selection, and the inspector then offers Delete, Duplicate and Ask agent for all of it.
- Select one or more items and click **Ask agent**, or right-click an item and choose **Ask agent about this**. Check the pinned time and targets, type your request, then send. Selecting something else won't redirect the draft. A picture stays local unless you choose to share it.
- When an agent or another program changes the open project, the timeline shows what it did: a green bar on each changed item and a green tick, with the seconds, where time was cut. **Show** in the status bar goes to the first change and **Undo** takes back a finished note. The marks go away with your next edit.
- In **Agent > Notes**, click **Compare** to see the saved edits before and after a run. Scrub both pictures together without moving your playhead. **Undo this note** restores the earlier edit if nothing else has changed since.
- Studio notes apply ops and refresh the preview. Agents render or open a video only when
  the note asks for one. The Agent tab has model and effort pickers, elapsed time and Stop.
  Checking an agent and signing in are on its card in **Connections**. Your latest note, reply and
  reported usage stay visible;
  tool output is folded below them.
- Talking-head Auto-edit keeps face boxes over time and places captions clear of the mouth
  and chin through crops and punch-ins. It moves or shrinks crowded pages, tries an upper
  slot clear of the hook, and reports pages it cannot safely show or check. Existing projects
  need Auto-edit again to collect face data.
- `veecut ops` reports safe-area clamps and actual caption boxes for layout changes;
  `veecut frame --at T` reports the caption placement at that time.
- Check frames stay in the project's `.cache/` by default. `frame` and `frames` refuse
  destinations in `inbox/` or `outbox/`, including symlink aliases.
- Moved or renamed a recording? Studio names the missing file and offers **Look in a folder**;
  `veecut relink` (or `--in DIR`) does the same from the terminal, `veecut status` marks the
  asset MISSING, and agents have a `relink` MCP tool. It matches by file name, refuses a
  different kind of file or a shorter one, asks when two files fit, and Undo takes it back.
- Need a second version, say a 16:9 cut of a 9:16 edit? Right-click a project on the welcome
  screen and choose **Make a copy**, or run `veecut copy --name "Wide version"`. The copy has
  the same edit and points at the same media; the original stays as it is. The same menu
  renames a project.
- Automatic hooks use complete short sentences. If none fits, Auto-edit omits the hook
  and asks for a line in review.
- **Needs review** in the Inspector lists Auto-edit decisions until you dismiss them. **Play this part** jumps to a time in the edit. If the note only refers to the original recording or has no time, choose **Play from start**. The Inspector and Guide also show **What VeeCut did to your recording**.
- The Guide tab walks a first edit in six steps, from adding a recording to the exported
  file, and the status bar names the current step. "Hide the guide" turns it off
  (`[studio] guide = false` in `~/.veecut/config.toml`). With no footage of your own, press
  "Try the 28-second sample · no speech download" on the welcome screen or run `veecut sample`: it puts a 28-second
  sample recording in `inbox/` that needs no speech model and no network to edit.
- Turn on **Safe area** (G) to see where to keep text clear of the edges. The guide never appears in the video.
- In **Export**, choose Shorts, YouTube, Feed or Square. Drag below the preview to check other moments without moving the timeline. **At playhead** returns to your edit position. **Match project** restores the original dimensions, including custom sizes. Only the exported copy changes.
- **Cancel export** works while Studio finishes the sound. The current step may take a moment to stop. A cancelled export leaves previous videos untouched.
- **Test a section…** starts with five seconds around the export preview, or half the edit for short videos. Scrub to a frame and choose **Start here** (I) or **End here** (O). Both frames are included. **Export section** writes a separate `-section.mp4` to `outbox/` at the selected shape and quality. It leaves your full video name alone and doesn't finish the Guide.
- In the same picker, **Ask agent…** highlights those frames on the timeline and opens an empty note. Type what to change, then choose **Send** or **Queue**. The agent gets the times and preview size, not an attached picture or video. If the edit changes first, mark the section again.
- **Review notes** shows the first cut’s open questions. **Check agent edits** shows failed or interrupted requests that may have left changes. **Back to export** or Esc restores your file name, folder, quality, shape and preview time. Reviewing a request never runs it again.
- Export checks the finished file (size, length, loudness, black frames) and keeps the result
  with Open video and Show in folder until the next export.
- **Export → Previous exports** separates **Versions**, **Sections** and **Finals** in `outbox/`, including files rendered by an agent. Select a file to see its length, dimensions and whether it has an audio track. Older tests may appear under Versions. Matching lengths do not mean two cuts are identical.
- **Refresh** picks up new files. Open a video, show it in its folder or copy its path. **Back to export** or Esc keeps your settings. The list uses filenames, not approval or quality checks. Files saved under custom names or elsewhere may not appear.
- Media > Generate makes pictures and video with your Higgsfield account, through its official CLI.
  Press **Connect Higgsfield** first and read what it gets and costs. If the CLI is missing, install
  it with the command shown; then approve sign-in in your browser. VeeCut never
  sees your password or token; Higgsfield keeps your sign-in. Choose Picture or Video, describe
  it and Check price before pressing Generate for the quoted credits. A picture from Files or
  This frame is uploaded to Higgsfield even when checking its price. Generate settings saves
  per-job and daily credit limits. Cancel stops waiting, not the server job; recent jobs can
  resume after reopening. Results open in Files with the new card selected and scrolled into view,
  an AI-generated badge and their prompt on hover, ready to drag or Add at playhead. The price
  and Generate button stay below the scrolling form. Export reminds you to label realistic AI content.
- With the Documentary kind, New edit adds "Find footage online (free, licence-tracked)" and "Choose B-roll files...".
- The Footage tab searches the free footage providers with thumbnails. Filter by Any, Videos or Images. The source list is folded; Pexels stays off until you connect it: open Sources, press **Connect Pexels** and paste a free key from pexels.com/api. VeeCut checks the key with Pexels and saves it in the workspace `.env` (or set `PEXELS_API_KEY` yourself). If one source does not answer, the panel says so in plain words and still shows the other results; if none answers, it asks you to check your internet connection. Each result shows its licence, author, length and why it is flagged, if it is. Add downloads it into the project; Add at playhead also places it on the B-roll track (2 s for a picture, up to 3 s for a video). Downloads run in the background and can be undone.
- The Sources tab lists every found file with its provider, licence, author and a button to open its page. Approve (I checked the rights) clears a flag; Flag with a reason adds one. Credit lines for the video description sit below with Copy credits.
- Exporting at final quality lists flagged sources nobody approved and stays disabled until each is approved or no longer used.
- In the inspector, clips have a Grade section (Look, Pixelate, Halftone, Vignette and Recolor; Soft mono is one of the looks) and the transitions Negative, Glitch, Tiles, Focus, Whip and Pixelate. On overlay tracks the transition is how the clip enters; picking a kind fills in its usual length. A cut-out clip shows its Mask with an Outline slider and Remove mask. A selected video clip on the main track offers "Cut out the speaker": a length from the playhead, an outline and an optional mega word.
- Text has the Keyword, Chapter, Shock, Black card, Mega, Marker and Meter presets, and every preset name explains itself on hover. Click one to add it at the playhead, or drag it onto the timeline to place it at that time. Marker wipes a highlighter band in behind its words; Meter is a twelve-segment bar that fills over the item's length, so one that spans the video shows story progress.
- In **Captions**, use **Previous** and **Next** to find a page. **Edit words** opens the caption at the playhead. Page length targets under **Advanced** take effect on rebuild.

Keyboard shortcuts (Cmd on macOS, Ctrl elsewhere):

| Keys | Action |
| --- | --- |
| Space or K | Play or pause |
| J / L | Back / forward 1 second |
| Left / Right | Back / forward 1 frame |
| Shift+Left / Shift+Right | Back / forward 5 seconds |
| Home or Enter / End | Go to the start / end |
| S | Split the clip at the playhead |
| Q / W | Cut off the clip before / after the playhead |
| Delete or Backspace | Delete the selection |
| Cmd+C / Cmd+V | Copy / paste at the playhead |
| Cmd+D | Duplicate |
| Cmd+A | Select all |
| Cmd+Z | Undo |
| Shift+Cmd+Z or Cmd+Y | Redo |
| N | Snapping on or off |
| F | Expand the preview or return to the edit. Esc also returns. |
| G | Show or hide the safe area in the viewer and export preview. |
| Cmd+F | Search styles in the Styles tab, otherwise find media by filename or generation prompt. Esc clears the search. |
| Cmd+Shift+F | Find spoken words. Enter steps forward, Shift+Enter back. Esc clears the search. |
| M | Pin a note at the playhead with the selected items |
| Cmd+K / Cmd+Enter | Open the Agent tab to type a note / send it |
| Cmd+= / Cmd+- / Shift+Z | Zoom the timeline in / out / to fit |
| Esc | Cancel a drag, close a dialog or clear the selection |

For development, `cargo run -p veecut-studio --example studio -- <workspace> [project.json]` starts the editor straight from the repository. Set `VEECUT_STUDIO_SHOTS=<empty directory>` and open a project at least 3 seconds long to save four screenshots: `00-paused.png`, `01-playback.png`, `02-playback.png`, and `03-agent.png` with the Agent tab: the model and effort pickers, or the offer to choose an agent. The editor then quits. This hook captures only the editor's own window and needs no GUI automation.

These options change what the hook captures. They take effect only with `VEECUT_STUDIO_SHOTS` set:

| Variable | Effect |
| --- | --- |
| `VEECUT_STUDIO_TAB=media\|sources\|footage\|agent\|guide\|inspector` | Opens that tab, saves only `00-paused.png` and quits |
| `VEECUT_STUDIO_SELECT=<item id>` | Selects that item first, so the inspector shows it |
| `VEECUT_STUDIO_AT=<seconds>` | Moves the playhead there before the first screenshot |
| `VEECUT_STUDIO_DIALOG=connections` | Opens Connections, over a project or, with `VEECUT_STUDIO_NEW_KIND`, the welcome screen. `VEECUT_STUDIO_CONNECT=claude` (or another agent, `higgsfield`, `pexels`, `groq`) opens the terms on that card. Nothing is connected. |
| `VEECUT_STUDIO_DIALOG=compare` | Shows the newest note with saved before and after edits |
| `VEECUT_STUDIO_DIALOG=review\|failed` | Show the draft or agent review panel reached from Export |
| `VEECUT_STUDIO_DIALOG=mix` | Inspect the available style parts without saving a mix |
| `VEECUT_STUDIO_TAB=mixes` | Show Saved mixes. `VEECUT_STUDIO_QUERY` filters mixes or, with `styles`, all installed styles. |
| `VEECUT_STUDIO_TAB=styles` and `VEECUT_STUDIO_PART=captions` | Compare one part across installed styles. Accepts any section name and an optional `VEECUT_STUDIO_QUERY`. |
| `VEECUT_STUDIO_DIALOG=export` | Show the export preview. Set `VEECUT_STUDIO_EXPORT_ASPECT` to `9:16`, `16:9`, `4:5` or `1:1` to preview a preset. |
| `VEECUT_STUDIO_DIALOG=section` | Show the test section around `VEECUT_STUDIO_AT` without writing a video. |
| `VEECUT_STUDIO_DIALOG=exports` | Show this project's earlier videos without opening a player. |
| `VEECUT_STUDIO_SAFE_AREA=1` | Show the safe area in the viewer and export preview. |
| `VEECUT_STUDIO_QUERY=<words>` | Filters `media` locally or runs the `footage` search (default `moon`). Captures wait for thumbnails. |
| `VEECUT_STUDIO_SOURCES=1` | With `footage`, opens the Sources list instead of searching |
| `VEECUT_STUDIO_TAB=preview` | Captures the expanded preview |
| `VEECUT_STUDIO_TAB=speech` | Browse spoken lines. `VEECUT_STUDIO_QUERY` filters them and `VEECUT_STUDIO_AT` selects a matching line at that time. |
| `VEECUT_STUDIO_SKILLS=1` | Opens the Manage skills window |

To check the whole first edit in one go, run `VEECUT_STUDIO_FLOW=<empty directory> veecut studio` in a fresh workspace. The editor makes the sample clip, runs Auto-edit, plays three seconds without sound, tries and applies just the Arcade captions, exports at the default quality, checks the file, closes the dialog and finds the video again. It saves a screenshot of each step and exits with an error if a step fails. It needs no network, speech model or agent account.

## Ten kinds of video

| Kind | For | What the recipe does |
| --- | --- | --- |
| `talking-head-short` | Reels, TikTok, Shorts | 9:16, cuts pauses and retakes, face crop, 1.15x punch-ins so no shot runs past 2.8 s, hook text, captions off the face, B-roll from `--broll`, music and sound effects from your style |
| `talking-head-long` | YouTube, Facebook feed | 16:9, natural cuts, 1.10x punch-ins about every 7 s, captions off the face, B-roll from `--broll` |
| `tutorial` | Screen recordings | 16:9, natural cuts, word-free silent stretches of 2 s or more played 2 to 8 times faster with a speed label (narration always at normal speed), subtitles low in the frame |
| `podcast` | Podcasts, interviews | One camera: gentle punch-ins. Two to four cameras: synced by sound, cuts to whoever speaks |
| `clips` | Long video to shorts | Finds the strongest 20 to 60 s moments and makes one vertical draft per moment. Optional `--broll` cutaways follow each clip's own sentences. |
| `vlog` | Trips, days, events | Footage cut to the music's beat, each shot used once, photos panned and zoomed |
| `explainer` | Faceless narration | Ordered images/video per sentence, hold/push/glide motion, heading cards, ducked music; big centered captions without visuals |
| `promo` | Launches, ads | Lines of copy slammed on the beat over footage, ending on a call to action |
| `music-video` | Songs, lyric videos | Footage cut on the beat, lyrics from LRC or transcribed from the song |
| `documentary` | A talking head as a fast documentary | 16:9, found pictures on most lines, re-coloured, with your face between runs, cut effects, word-by-word captions, a click on every change and a music bed cut under the punchline |

## The faceless explainer

Record your own short narration and arrange owned or licensed visuals in story order:

```sh
veecut edit --kind explainer --voice inbox/narration.m4a --broll inbox/chart.png inbox/demo.mp4 --motion glide --music my-sounds/music/bed.mp3
veecut edit inbox/narration.mp4 --kind explainer --broll inbox/chart.png inbox/demo.mp4 --motion hold --no-render
```

Without `--voice`, an audio source supplies narration, or the first video supplies its sound when no audio source is given. `--voice` always takes precedence. Visuals repeat to cover narration; short B-roll repeats within its sentence without shifting later shots. Visual video audio stays muted. Music follows the style's sound setting.

`--motion hold` leaves framing still, `push` adds a smooth 1.0x to 1.12x zoom, and `glide` adds restrained zoom and alternating focus movement. These options apply to images and videos and are valid only for `explainer`. Omission preserves the original recipe motion. In Studio's New edit, choose Explainer, narration audio or video, ordered B-roll/images, optional music and Recipe default, Hold, Push or Glide.

Write an original factual script and plan its visual beats before recording. Inspect each beat with `veecut frames -p SLUG` and `veecut frame -p SLUG --at T`, then render with `veecut render -p SLUG` and watch the whole draft. After approval, use `veecut render -p SLUG --final`. Original media stays unchanged.

This workflow uses VeeCut's shared Rust preview/export compositor; it installs no external renderer or generation model. Own recordings and local transcription need no paid generation API, though transcription setup may download a model and configured Groq uploads audio. Generated characters and depth/parallax remain external: import finished, rights-cleared clips normally. See [CREDITS.md](CREDITS.md#faceless-and-animated-shorts-source-review) for the reviewed packs' licences and limits.

## The documentary edit

`veecut edit --kind documentary` turns a talk to camera into a fast documentary in the style of NextPhase Editor V1. Found pictures cover most lines, each re-coloured (teal, mono, warm, cold or natural) and slowly pushed in, while your own camera stays as it is. Your face comes back between runs of pictures, about 30 percent of the time. Between pictures sit cut effects: a one-frame white box, a negative, a datamosh, a 3x3 tile reveal, a rack focus or a whip. Small captions appear word by word; stressed words, numbers and words like "nothing" get display words. Every picture change gets a click, and the music bed runs under your voice and cuts out under the punchline. The pacing, levels and type sizes are Editor V1's published measurements; VeeCut copies none of its code, text or sounds (see [CREDITS.md](CREDITS.md)).

```sh
veecut edit inbox/take.mp4 --kind documentary --find --music my-sounds/music/bed.mp3
veecut edit inbox/take.mp4 --kind documentary --broll inbox/office.mp4 inbox/chart.png
```

`--broll` brings your own pictures, which go first. `--find` searches free footage for the rest of the lines. Each search pairs a line's own name or concrete word with the video's subject (the things you say more than once), so "the test" becomes "sls test" in a video about the SLS. Results only go in when their title matches the search, and titles about abuse, violence or sex are left out. Found footage is still matched by words, so look at every picture before you publish.

### Found footage and rights

`veecut find "IDEA"` searches the NASA Image and Video Library, Wikimedia Commons, the Internet Archive and Openverse, plus Pexels when `PEXELS_API_KEY` is in `.env`. It numbers the results and saves a contact sheet to `.veecut/find/last.png`. `veecut fetch N` downloads number N into `footage/` (at most 150 MB for a video, 40 MB for a picture, preferring medium-size renditions), checks that it really is a picture or a video, and adds it to the project with its source, licence and credit line. `--find` does the same for each run of pictures, up to 12 files per edit, and skips anything flagged. A fetched file keeps its licence record (`<file>.source.json`) wherever you use it later, for example as `--broll` in another edit.

Each file keeps its own licence, recorded in the project. `veecut sources` shows the rights table; `veecut sources --credits` prints credit lines for the video description.

| Licence | VeeCut |
| --- | --- |
| Public domain, public domain mark, CC0 | Allowed |
| CC BY, CC BY-SA | Allowed; the credit line says the work was re-coloured, cropped and cut |
| Pexels License | Allowed; credited as "Photo by NAME on Pexels" |
| Non-commercial (NC) | Flagged: no commercial use |
| No derivatives (ND) | Flagged: VeeCut always re-colours, crops and cuts |
| GFDL only | Flagged: it needs the whole licence text shipped with the video |
| Fair use, non-free, unknown or missing | Flagged: a person must decide |
| NASA files whose credit names someone else or that mention copyright | Flagged: only NASA's own media is public domain |

A final render refuses flagged files you have not approved; drafts still render. Check the file's page and licence, then run `veecut sources --approve ASSET` yourself in a terminal or press Approve in Studio's Sources tab. Approval is yours alone: `--approve` needs an interactive terminal, agent `ops` cannot approve or unflag a source, and the MCP `sources` tool has no approve option.

### Generate pictures and video with Higgsfield

Install the [official Higgsfield CLI](https://higgsfield.ai/cli) yourself, for example with
`npm install -g @higgsfield/cli`, then run `veecut connect higgsfield` in a terminal. Sign-in
opens Higgsfield's consent page in your browser. VeeCut never reads your Higgsfield password
or token; the official CLI keeps your sign-in. `veecut connect` and `veecut doctor` show
readiness, plan and credits without your email. `veecut connect higgsfield --json` only
checks status; `--login` forces sign-in again when used without `--json`.

```sh
veecut generate models --image --json
veecut generate models --video
veecut generate picture --prompt "A paper boat crossing a puddle" --cost
veecut generate picture --prompt "A paper boat crossing a puddle" -p my-edit
veecut generate video --prompt "Slow push toward a paper boat" --param duration=5 --add --at 8 -p my-edit
veecut generate kling3_0_turbo --prompt "Rain on a city window" --cost
veecut generate jobs --json
veecut generate wait JOB_ID -p my-edit --add --at 8
```

`picture` defaults to `gpt_image_2_6`; `video` uses `seedance_2_5` with draft mode, 5 seconds
and 720p. The project supplies the picture shape when the model supports it. Use any listed
model ID in place of `picture` or `video`, and repeat `--param NAME=VALUE` for its settings.
`--image PATH` supplies a local starting picture or video. **Higgsfield uploads that file,
including for `--cost`.** The Seedance default switches to reference mode when you supply it.

Every generation gets a price first. `--cost` returns the quote without creating a job and
works outside a workspace. To generate, confirm the quoted credits in a terminal, or pass
`--yes` to accept the quote without prompting. A noninteractive command without `--yes`
cannot spend credits. `--json` formats the result but does not grant consent. Even unlimited
Higgsfield plans charge credits for CLI generations; VeeCut refuses a changed price or a job
over either configured limit.

What it cost on 2026-12-11 (Ultra plan; prices change, so `--cost` is the source): a picture with
the default model 0.75 credits; a 5-second draft video 15 credits (480x854), a full 720p one 35;
a 22-second explainer with six generated pictures 4.5 credits and about two minutes.

To fill missing visuals while making an edit:

```sh
veecut edit inbox/narration.m4a --kind explainer --generate-pictures --motion glide --no-render
veecut edit --kind promo --music inbox/music.m4a --copy inbox/copy.txt --generate-pictures
veecut edit inbox/song.m4a --kind music-video --copy inbox/lyrics.lrc --generate-pictures
veecut edit inbox/take.mp4 --kind documentary --generate-pictures
```

Add `--picture-style "paper collage"` to choose the picture style. Explainer uses one picture
per narration sentence or spoken phrase, after supplied visuals each cover one sentence. Promo makes one per
copy line only when there is no footage. Music-video uses lyric lines or musical sections
when there is no footage. Documentary searches free footage first and generates only missing
lines. VeeCut animates the stills itself. Failed pictures leave the recipe's caption or speaker
fallback, with the affected line in review; later pictures keep their original times.

Before any jobs start, VeeCut prints the picture count, total credits, balance and allowance
left today. Confirm in the terminal, or pass `--yes` to accept that quote without prompting.
The total must fit the daily limit, and each picture must fit the per-job limit. This feature
sends script text to Higgsfield, not narration audio or local pictures. Your configured
transcription provider still applies. Review factual illustrations and label realistic AI
content when publishing.

In Studio's New edit, open **Make missing pictures (paid, Higgsfield)** to see an
estimate before Auto-edit. Spending is capped at 1.5 times that estimate, within your limits
and balance. If the actual quote exceeds the cap, the edit stops before generating pictures.
VeeCut never sees your Higgsfield password or token.

```toml
# ~/.veecut/config.toml (or $VEECUT_HOME/config.toml)
[higgsfield]
max_credits_per_job = 40
max_credits_per_day = 200
agents_may_spend = false   # true lets agents create paid jobs within these limits
```

An agent can always check a price. It cannot create a paid job, through MCP, `veecut generate`
or `edit --generate-pictures`, until you set `agents_may_spend = true`: nothing proves to VeeCut
that you approved the price an agent repeats.

The daily limit covers the last 24 hours across VeeCut workspaces. Generation requires an
existing workspace. Files download to `footage/` with Higgsfield provenance and an
AI-generated credit line, then import into the selected project. As with other project
commands, `-p` chooses a slug, folder or `project.json`; without it VeeCut uses the most
recently changed project. Without any project the file stays in `footage/`; VeeCut never
creates an edit for you. `--add` also places it on B-roll at `--at` or the end, and requires
a project before spending. Omit `--add` to import without changing the timeline.

Waiting stops after two minutes or Ctrl-C; the job keeps running at Higgsfield. Its ID stays
in `veecut generate jobs`. Resume with `veecut generate wait JOB_ID`; it uses the original
project unless you pass another `-p`, and never creates a second paid job. Repeat `--add`
and `--at` when resuming if you want B-roll placement.

If VeeCut stops before saving a newly created job's ID, the next generation or
`veecut generate jobs` checks Higgsfield's job list for the same model, prompt and creation
time. A single match restores the job and its spend record without generating again.
When the match is uncertain, run `veecut generate jobs --reconcile` in a terminal. Choose
a listed job ID or enter one you checked in Higgsfield; VeeCut verifies it directly even if
the recent-job list is incomplete or unavailable. Press Enter to leave the pending record
unchanged. Type `none` only after checking Higgsfield yourself and confirming no job was
created. Clearing the record
allows another paid generation; a job that already exists may still have cost credits.
Recovery never needs manual edits to the jobs file or spend ledger, and `--yes` cannot
answer the recovery prompt.
The prompt shows the creation's fingerprint. If another window replaces or resolves that
creation while you decide, your old answer is refused; run the recovery command again.

### Cut-out and the mega word

`veecut cutout --at T --dur D --mega WORD` cuts you out of your own camera inside one main-track clip and puts a huge red word behind your head, between the picture and your cut-out. `--world FILE` places a picture behind you; `--outline W` sets the white sticker edge (default 0.006 of the frame height). The cut-out runs MODNet (Apache-2.0) in Rust with tract. The first cut-out downloads the model once, about 26 MB, to `~/.veecut/models`, and checks it against a pinned SHA-256; masks are cached in the project. Once the model is there, the documentary recipe adds mega words by itself. `veecut doctor` says whether it is downloaded.

### The sound kit

VeeCut synthesizes its sound kit and writes the WAVs to `.veecut/sfx/v3/`. `veecut sfx` lists the files, including clicks, film cues, a chiptune loop, Graphite's `tonal_pop` and `shimmer`, and Eyeshine's `forest_night`, `heart_thud`, `breath_in`, `breath_out` and `twig_snap`. The documentary edit places each hit 8 ms after its picture change at a fixed level under your voice (clicks 4.5 dB under). Other recipes use your files from `my-sounds/sfx/` when text lands, or the kit's tick when that folder is empty.

### The words check

`veecut qa outbox/<slug>-v1.mp4 --words` transcribes the render again and compares it with your transcript. It lists words that went missing or came back different, and says whether a cut sits within 0.25 s or a sound or music clip starts within 0.15 s of each. Run it before a final: a click or the bed can mask a short word. It runs locally unless your config picked Groq.

## Styles

A skill is a folder with a `SKILL.md` that tells agents how to edit. A skill with a `veecut.toml` look pack also appears as a style. Applying it changes the project in one undo step.

In **Styles**, **For this video** shows styles suited to your edit and reusable mixes. Choose **Saved mixes** to see just mixes. **Info** lists the parts a card changes and lets you copy its name for an agent. **Try** previews it. **Apply** or dragging its thumbnail onto the picture commits it.

Studio refreshes local styles after an agent run, even if it stopped or failed. For edits made in another app, choose **Manage skills > Refresh installed**. If a style changes during a preview or while you fill in its inputs, review the updated style before applying it. Refreshing never applies a style.

Press Cmd+F (Ctrl+F on Windows) in Styles to search by name or part. Use Up and Down to pick a result, Enter to preview it and Esc to clear the search. Previewing leaves the edit alone.

To mix styles, open **Use only…** on a card. Each row is one part the style offers, such as Captions, Music or Transitions. Click the name to apply it immediately. To preview it first, click **Try** on its row or drag the name onto the picture. Play the video to hear music or sound effects. Choose **Apply** to keep the change in one undo step or **Cancel** to keep the original. Music, sound effects and overlays replace only that part’s generated items. Other parts and the base style stay as they were.

To compare the same part across packs, choose **Styles > Parts** and pick a part. For example, **Captions only** shows every installed style or mix with caption settings. Use **Try**, Enter in search, or drag a thumbnail onto the picture to preview just the captions. **Apply** changes only that part. For Music or Sound effects, choose **Try** then **Play** to listen. Click the **×** beside the part name to return to your previous category.

The **Parts** menu shows the last pack used for each part. **Check again** compares the installed files to the saved versions. If a pack changed or went missing, the check leaves the edit alone. You can still adjust the timeline by hand. `veecut status --json` and MCP `status` report the same information under `style_parts`.

**Styles > Save mix** saves just the parts you choose in this workspace. Try the new card on another edit or drag it onto the picture. Applying it leaves the other parts and base style alone. Music and effects use verified built-in kit rules, not personal files or manual volume changes. Overlays include their fixed words and start unchecked. No recordings, transcripts or font files are bundled. Older editors without `parts_only` cannot apply these mixes.

**Sharing with an older editor?** Recording style sources saves project format 4. For the v0.2.0 pre-release, right-click the project in **Projects** and choose **Copy for older editors**, or run `veecut copy --for-v3 -p SLUG`. The separate copy keeps the edit, including the base look and all styled items, but omits the per-part source history. The original keeps everything. Opening a project or trying a style does not upgrade it.

Check the copy in the receiving editor before exporting. The v0.2.0 pre-release can show later words too early in Reveal captions on bright footage. Export from the newer build if you need its rendering fixes.

Schema 2 styles can take inputs such as pictures or an accent colour and place keyed layers and sounds at events such as spoken words, cuts or beats. Older schema 1 styles still load. Run `skills apply --dry-run` to see when each trigger fires before changing the project.

```sh
veecut skills add ~/Downloads/a-skill.zip        # or a folder, .tar.gz, GitHub owner/repo, Google Drive file or folder, or https link
veecut skills list --installed                   # mixes and their parts, full styles, agent skills and licence notes
veecut skills list --installed --only music      # styles and mixes with a music bed
veecut skills list --installed --mixes --query "news"    # saved mixes matching the name or description
veecut skills check NAME                         # id, digest, the parts it styles, slots, engine requirements, files and fonts
veecut skills apply NAME -p SLUG                 # restyle a project; veecut undo takes it back (--only SECTION for one declared part)
veecut edit --skill NAME                         # run the recipe, then apply the look before the draft renders
veecut skills new my-look --from-project -p SLUG # save this project's look as your own skill
veecut skills new my-mix --from-project --only captions,music -p SLUG
veecut skills remove NAME
```

VeeCut copies and inspects an added skill but never runs the scripts inside it. `skills add` and `skills check` list any scripts and licence files they find, and warn "No licence file: personal use only; do not redistribute" when there is none. Agents are told not to run them either: the workspace `AGENTS.md` and the core skill forbid running skill scripts or installing their tools, and the installed `SKILL.md` of a skill with scripts (added or from the catalog) starts with a VeeCut note saying so. A public Google Drive folder link works when the folder holds exactly one `.zip` or `.tar.gz`; VeeCut picks that archive and ignores the other files.

Use `--set KEY=VALUE` to override a style variable and `--slot NAME=VALUE1,VALUE2` to fill an input slot. Repeat the flags for more inputs. For image slots, use project asset IDs, absolute paths, or paths relative to the project folder.

`veecut init` installs four looks:

- `veecut-arcade`: pixel blocks on pictures, a pixelate transition on every cut, an HP meter across the whole video, Press Start 2P captions and a chiptune bed, with a coin on each text entrance and a blip on each cut. It also sets the canvas to 9:16.
- `veecut-editorial`: soft black-and-white pictures on a paper background, Inter reveal captions, a coral `#D97757` accent and marker highlight, a whip on every second cut and a soft sub thump on cuts.
- `veecut-skylight`: premium 9:16 podcast clips after the free Skylight skill by Final Phase. Lowercase DM Sans captions about 65% down with a pale `#CFE0F5` keyword and no box, a `#2A5CFF` marker band, a 0.17 s focus-in on every cut and a slow push on B-roll. No sounds or music. Use it with `--kind clips` or `--kind podcast`: `veecut edit inbox/podcast.mp4 --kind clips --clips 2 --skill veecut-skylight`.
- `veecut-graphite`: a 9:16 talking-head look adapted from Final Phase's Graphite. White phrase captions and red script accents give way to grey graph-paper cards timed to marked words. It leaves the camera and music alone.

First-party add-ons are installed separately from [the `looks/` catalog](looks/index.json). Use `veecut skills add veecut:eyeshine` for the moonlit, faceless horror look. For speech-timed paper cutouts:

```sh
veecut skills add veecut:archive-cutout
veecut skills check archive-cutout
veecut skills apply archive-cutout -p SLUG --set 'accent=#D22836' \
  --slot pictures=asset-3,asset-4 --dry-run
```

Replace the example asset IDs with image IDs from `veecut status --json`. Remove `--dry-run` to apply. Third-party styles can also be added from a folder or an archive.

Use `veecut skills add veecut:gallery` for a 9:16 or 16:9 talking-head style with paper cutaways, spoken-word cues and a blue quote card.

The built-in styles' clip grades and camera motion change pictures and B-roll, not your own camera. `veecut init` rewrites the built-in looks, so save changes under a new name. To turn someone else's skill into a look pack, point your agent at [`reference/skills.md`](crates/veecut-engine/skill/reference/skills.md); each workspace has a copy in `.agents/skills/veecut/reference/`.

### Add-on skills from creators

Creators share free video skills as Drive folders. These two were tested with VeeCut on 2026-11-24; add them with `veecut skills add <link>`. Each keeps its own licence and credit.

| Skill | By | Licence | What VeeCut does with it |
| --- | --- | --- | --- |
| [Skylight](https://drive.google.com/drive/folders/1eoeFQKOTJ8IDDCpgtKWhz9ExG622jLaZ): a long podcast into a premium 9:16 clip | Final Phase | MIT | Its own pipeline (Node, Python, HyperFrames) is not run. The built-in `veecut-skylight` look recreates its caption, colour and cut style natively; the add-on's `SKILL.md` stays available to agents as reference. A free model (Hy4 flash Free) made a 22.6 s Skylight-style clip from a 17-minute NASA podcast in about 6 minutes. |
| [Drama Autopilot](https://drive.google.com/drive/folders/1FOPljXnhjRbP9KLHIsB_Jg9dR2u1TPMV): a whole AI short-drama series | Not named in the pack | None: personal use only | An agent-only skill built on Higgsfield's `/short-drama` flow, which exists only in [Higgsfield's MCP connector](https://higgsfield.ai/mcp), not in its CLI or in VeeCut's Higgsfield tools. Run it in an agent connected to that MCP server, then import the finished episodes as ordinary media to edit them in VeeCut. |

VeeCut's built-in looks contain none of these packs' code, art, sounds or fonts. See [CREDITS.md](CREDITS.md#creator-add-on-skills).

## Skills catalog

`veecut skills recommend --kind K` shows the best catalog skills for a kind of video: SAFE ones, tested first, then by stars. `veecut skills search Q`, `show REPO`, `install REPO`, `update [REPO]` and `remove REPO` do the rest. VeeCut never runs anything from a skill repository: it downloads the repository at a pinned commit, copies the folders that hold a `SKILL.md` into the workspace and records the commit in `skills.lock.json`. Each skill keeps its own license. Many catalog skills need Node, Chrome, Remotion or HyperFrames; read a skill's README before you use it.

After its daily sync VeeCut names the installed skills that have a newer version; `veecut skills update` installs them. Installing, adding, updating and removing skills are yours to do: these commands refuse when an agent runs them.

The catalog settings live in `~/.veecut/config.toml` (or under `VEECUT_HOME`):

```toml
[skills]
auto_sync_hours = 24   # 0 turns automatic syncing off
auto_update = false    # true installs new versions of SAFE skills after a sync
safe_only = true       # refuse skills not graded SAFE unless you pass --force
```

## Model evaluation harness

`veecut-eval` is an unpublished workspace tool. Its fixture manifest and media live outside
git, by default in `~/veecut-eval/`. Media, run workspaces and screenshots need their own
backup; they are not included in the repository.

```sh
cargo run -p veecut-eval -- baselines
cargo run -p veecut-eval -- run --screening
cargo run -p veecut-eval -- run --fixture ths-s-mark-pond-31s --task caption-size \
  --agent opencode --model opencode/hy4-flash-free --trials 2
cargo run -p veecut-eval -- ladder --fixture ths-s-mark-pond-31s --level 2
cargo run -p veecut-eval -- ladder --fixture ths-s-mark-pond-31s --level 2 \
  --rungs haiku@low,gpt-5.6-luna@low --allow-paid
cargo run -p veecut-eval -- report
```

`baselines` runs each fixture's recipe locally on CPU, with no agent and no render. It
links inputs into `work/baselines/<id>/inbox/`, records `baseline.json`, `report.json`
and `baseline.log`, and skips completed baselines. Failed attempts remain available
when retried. `--fixture`, `--kind` and `--length` accept comma-separated filters.
Use `baselines --screening` to prepare only the six screening fixtures.

`run --screening` runs all nine listed OpenCode free models once at their default
variant on five tasks, plus a visual task on the four image-capable models: 49 runs.
Runs are sequential. Each gets independent input copies under `work/runs/`; failing
workspaces and agent logs remain for inspection. Ordinary `run` also accepts `--task`,
`--level`, `--effort` and `--trials`. `--timeout` overrides the 600-second deadline
(1,200 seconds for level 1 on L/XL fixtures); the deadline uses the engine's Stop handle.
Use `run --agent antigravity --allow-paid` for an explicit Antigravity evaluation.
The harness cannot verify your Google plan, so it does not run Antigravity automatically.

Results append to `results/YYYY-MM-DD.jsonl`. Existing cells are skipped; `--rerun`
starts a new generation without overwriting prior evidence. `ladder` requires two
passes, with a third trial after a split, before recommending a rung. Paid models
are refused unless the caller explicitly supplies `--allow-paid`. Custom agent
commands are refused because they can override the requested model.

`ladder --rungs` selects a comma-separated list before any probe or trial: `free` (or
`opencode`), `claude`, `codex`, or a model with optional `@EFFORT`, such as `haiku@low`.
A model alone selects all its ladder efforts; `@default` selects no explicit effort.
Paid selections still require `--allow-paid`.

Before a free model's first trial in a batch, the harness makes one small real availability
request, bounded by `--probe-timeout` (20 seconds by default). An unavailable model is
recorded under `results/deferred/`, not as a failed trial, and does not affect reliability
or result totals. An exhausted free allowance defers the remaining selected free rungs
without more probes. A deferred free rung blocks paid escalation for that task; a paid-only
`--rungs` selection skips free probes. Run the same command later to retry; `report` lists
open deferrals separately.

After fixing a check, use `recheck --failure-class check` to judge retained run artifacts
without calling a model. Rechecks append linked rows and preserve the original run's
time, tokens and cost. Reports label these as offline rechecks, count each original
attempt once, and do not treat a recheck as another reliability trial.

Private task expectations, logs, answers and frozen check inputs live under
`results/artifacts/<run-id>/`, outside the agent workspace. Tasks start from a state
that fails their check, so doing nothing cannot pass. A run that accessed private
check expectations is marked invalid and needs a fresh live trial; recheck cannot
make that run valid.

`report` prints per-kind, length and task summaries, the screening table and failure
evidence. `report --out FILE` saves it. Pass `--root DIR` or `--manifest FILE` before
the subcommand to use another fixture collection. A one-trial screening pass is not
a reliability recommendation. Visual checks disclose their detector-derived face
evidence; missing evidence is a check failure, not proof that captions are safe.

## Privacy

- Your recordings stay where you put them. VeeCut never modifies `inbox/`; drafts and finals go to `outbox/`.
- Video, pictures and sound are processed on your computer.
- Transcription is local unless you give VeeCut a Groq key, in **Connections** or the workspace `.env`; then audio goes to Groq.
- Studio starts no agent and asks Higgsfield, Pexels or Groq nothing until you connect it.
- The network is used to download whisper models and the cut-out model on first use, to sync the skills catalog from GitHub and to download skills you install or add from a link.
- Footage search and downloads (`veecut find`, `veecut fetch`, `veecut edit --find` and Studio's Footage tab) send your search words to the providers searched and download the chosen files. Nothing is uploaded.
- Coding agents send your prompts and what they read (such as transcripts and command output) to their model provider.
- `veecut init` keeps `.env`, `inbox/`, `outbox/`, `my-sounds/`, `footage/` and `.veecut/find/` out of git with a `.gitignore`.

## More

- [docs/why.md](docs/why.md): what VeeCut is for, next to a normal editor and next to an agent running ffmpeg.
- [docs/harnesses.md](docs/harnesses.md): which coding agents find VeeCut in a workspace, through which file, and what was verified.
- [docs/architecture.md](docs/architecture.md): crates, the project model, the Editor API, skills and look packs, and the full command line.
- [CREDITS.md](CREDITS.md): the projects VeeCut learned from, bundled fonts, the cut-out model, libraries and the footage providers' terms.

## License

MIT. See [LICENSE](LICENSE).
