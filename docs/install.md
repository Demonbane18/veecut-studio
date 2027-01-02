# Install VeeCut Studio

VeeCut is tested on Macs with Apple silicon. Windows (x64) is early. There is no Linux download, but you can [build it from source](#install-from-source).

VeeCut opens and saves video with FFmpeg 5.1 or newer. If your computer has none, or an old one, the app offers to get one that only VeeCut uses. `veecut doctor --ffmpeg` does the same in a terminal.

These pages describe the newest version. The [changelog](../CHANGELOG.md) says what changed in it.

## Download for Apple silicon

1. Download [`veecut-macos-arm64.zip`](https://github.com/Demonbane18/veecut-studio/releases/latest/download/veecut-macos-arm64.zip) from the [newest release](https://github.com/Demonbane18/veecut-studio/releases/latest) and unzip it.
2. Move `VeeCut Studio.app` to Applications and open it. Your projects go in `~/Movies/VeeCut`.
3. If the start screen says that FFmpeg is missing, press **Get it**. If you use [Homebrew](https://brew.sh), `brew install ffmpeg` works too.

**If your Mac blocks it:** the app is not notarized by Apple. Try to open it once, then press **Open Anyway** in **System Settings > Privacy & Security**. If you trust the download, you can also run this in the unzipped folder before you move the app:

```sh
xattr -dr com.apple.quarantine "VeeCut Studio.app" veecut
```

The `veecut` file beside the app is the command for the terminal. Run `./veecut --help` there, or put it on your `PATH`.

<details>
<summary>Which release has what, and how each one was tested</summary>

- [v0.7.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.7.0) is the release to use. It covers names, links and other text on a screen recording, adds no second captions to a recording that has some, and can cut only the long pauses. Covering was tried on a nine-minute recording on a Mac, where every frame was checked, and with test pages on a Windows 10 PC and on GitHub's Windows machine. Watch such a video before you post it: parts of names can stay readable, and faces and pictures are not covered.
- [v0.6.2](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.6.2) closed a security hole in how earlier versions start [OpenCode](agents.md), also for a provider with a key. On Windows it also exports long edits through a `.cmd` FFmpeg, and a save waits up to two seconds for another program that has the project open. Tested on a Mac and on a Windows 10 PC.
- [v0.6.1](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.6.1) protects voice recordings and finished exports when a save fails. On Windows it retries brief file locks. Recovery and exports were tested on a Mac, and held files on GitHub's Windows machine.
- [v0.6.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.6.0) closed a security hole that every version before it has: a workspace from someone else could run programs on your computer once [OpenCode](agents.md) took a request in it. Requests go to any connected agent that can work, and you can pay a model provider with your own key. Tried on a Mac with OpenCode's free models and with Claude. Not tested yet: a provider with a real key, and Grok Build and Qwen Code with a real account.
- [v0.5.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.5.0) let an agent make its own graphics with [Free hand](agents.md#free-hand), used styles only when you pick them, and fixed speech to text on Windows PCs without AVX-512. Free hand was tried on a Mac with Claude, Codex and OpenCode.
- [v0.4.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.4.0) made VeeCut a full editor, got ffmpeg by itself and added voices, music and edits by typing. The [README](../README.md#any-kind-of-video) says how far each kind of video is. Not tested yet: a real microphone, Gemini and ElevenLabs voices, a Pexels search, and footage in 4K, at 60 frames a second or from an iPhone.
- [v0.3.1](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.3.1) is v0.3.0 with one fix: Higgsfield no longer fails after one lost connection. Before the release, the whole first edit (sample, first cut, play, export) ran in the app on an Apple Silicon Mac mini.
- [v0.3.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.3.0) made agents and services opt-in, added editing on the picture itself, and made long, HDR and Taglish recordings work.
- The [v0.2.0 pre-release](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.2.0) added the guided first edit, styles you can mix part by part, drag and drop, Higgsfield and faster export.
- [v0.1.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.1.0) is the first release. Please don't use it: a workspace from someone else could run programs on your computer even without an agent.
- For a development build, sign in to GitHub and download the `veecut-macos-arm64` artifact from a successful [Package macOS run](https://github.com/Demonbane18/veecut-studio/actions/workflows/package-macos.yml?query=branch%3Amain) on `main`.

CI builds VeeCut and runs every test on macOS, Ubuntu and Windows (x64).

</details>

## Windows

1. Download [`veecut-windows-x64.zip`](https://github.com/Demonbane18/veecut-studio/releases/latest/download/veecut-windows-x64.zip) and unzip it.
2. Open PowerShell in that folder, make a workspace and start the editor:

```powershell
.\veecut.exe init "$HOME\Videos\VeeCut"
.\veecut.exe --workspace "$HOME\Videos\VeeCut" studio
```

3. If the start screen says that FFmpeg is missing, press **Get it**, or install it yourself with `winget install Gyan.FFmpeg`.

`veecut.exe` is not signed, so SmartScreen may warn the first time. `.\veecut.exe doctor` shows what is ready and what is missing.

CI runs every test on Windows. On a Windows 10 PC we also tried a whole first edit of the sample, stabilizing, exports, undo and redo, and requests to OpenCode's free model. Mouse and keyboard work in the editor, speech to text, AI voices, recording and **Get it** for FFmpeg are untried there. Speech to text on the PC itself needs a processor with AVX2, which most PCs since about 2013 have; without it, use Groq.

<details>
<summary>Development builds and building on Windows</summary>

- For a development build, sign in to GitHub and download the `veecut-windows-x64` artifact from a successful [Package Windows run](https://github.com/Demonbane18/veecut-studio/actions/workflows/package-windows.yml?query=branch%3Amain) on `main`.
- To build from source, install Rust 1.95 or newer, Visual Studio Build Tools with the C++ workload, CMake, and LLVM (bindgen uses its clang to build local transcription). Then follow [Install from source](#install-from-source). If the build can't find clang, set `LIBCLANG_PATH` to LLVM's `bin` folder.
- For coding agents installed with npm, VeeCut follows the Windows `.cmd` file to the program behind it.

</details>

## What it downloads later

VeeCut fetches these once, the first time you use what needs them, and then works offline. The sample needs none of them.

| For | Size |
| --- | --- |
| FFmpeg, if your computer has none | 58 MB, 120 MB on Windows |
| Hearing what is said, for cuts and captions | 574 MB |
| AI voices in English | 68 MB |
| AI voices in Filipino, Taglish and seven more languages | 2.0 GB |
| Finding a person, to blur or remove the background | 26 MB |

They go to `~/.veecut`. VeeCut asks before it downloads FFmpeg or a voice.

## Install with a coding agent

Claude Code, Codex or OpenCode can do it for you. Open your agent in any folder on your Mac and paste this.

```text
Install VeeCut Studio (https://github.com/Demonbane18/veecut-studio) on this Mac for me.

1. CHECK. Confirm this is an Apple Silicon Mac (uname -m says arm64). If it isn't, stop and tell me
   the prebuilt app won't run here; offer the source build in step 3 instead.
2. FFMPEG. Run `ffmpeg -version` and `ffprobe -version`. VeeCut needs 5.1 or newer. If either is
   missing or older, run `veecut doctor --ffmpeg` after step 4. It downloads 58 MB and gets one that
   only VeeCut uses.
3. GET THE APP, first option that works:
   a. If a release includes veecut-macos-arm64.zip, download the newest one from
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
   and what is missing (a model for speech downloads the first time I edit my own recording).
6. OPEN IT. Run `open ~/Applications/"VeeCut Studio.app"`. It makes the workspace ~/Movies/VeeCut on
   first launch. Tell me to press "Try the sample" first, or to drop a video of myself
   into the window, and then "Make a first cut".

Rules: change nothing outside ~/Applications, ~/.local/bin, ~/Movies/VeeCut, ~/.veecut, the temporary
folder and the tools above. Never run scripts that come inside skills or style packs; VeeCut doesn't need
them. Don't connect any agent or service to VeeCut; I do that myself. Don't post, publish or upload
anything.
```

## Install from source

Install Rust 1.95 or newer, FFmpeg (the tests need it), CMake and a C++ compiler. On Ubuntu, install `clang`, `libclang-dev`, `pkg-config` and `libasound2-dev` as well.

```sh
git clone https://github.com/Demonbane18/veecut-studio
cd veecut-studio
cargo install --path crates/veecut --locked
```

`veecut studio` then opens the editor.

To build without speech to text on your computer (no CMake or C++ compiler needed), use `cargo install --path crates/veecut --locked --no-default-features --features studio`. Speech to text then needs a free Groq key.

To work on the code, read [CONTRIBUTING.md](../CONTRIBUTING.md).

<details>
<summary>Measure render time</summary>

To see where render time goes, set `VEECUT_TIMINGS=1`. `veecut render` then prints one line per export stage (audio, video, post) to stderr, and the video line splits out the time spent waiting for decoders, compositing and waiting for the encoder. `cargo test -p veecut-engine --no-default-features --release -j 4 -- --ignored compose_bench --nocapture` composes 60 frames of a generated still at 1080p and 2160p with one feature on at a time. It prints milliseconds per frame and a hash of the frames, so a speed change that moves a pixel shows up as a new hash.

Crop and zoom resizing uses parallel workers without changing the filter. The [render architecture](architecture.md#render) records a repeatable 20-second synthetic benchmark, before and after timings, memory use and pixel-identity checks.

</details>

## Check a download

From v0.3.0 on, each ZIP has a SHA-256 file and a signed record of the commit and workflow that built it. Download the ZIP and its `.sha256` file into one folder, then run these there. The second needs the [GitHub CLI](https://cli.github.com).

```sh
shasum -a 256 -c veecut-macos-arm64.zip.sha256   # Windows: compare it with Get-FileHash veecut-windows-x64.zip
gh attestation verify veecut-macos-arm64.zip --repo Demonbane18/veecut-studio
```

Those ZIPs also hold `THIRD_PARTY_NOTICES`, the licences of everything built into VeeCut.

## Check your setup

`veecut doctor` checks FFmpeg, speech to text, the agents you connected and the skills catalog. It changes nothing. For Claude Code and Codex it tells a signed-out account from a broken configuration.

VeeCut looks for FFmpeg on your `PATH`, in the usual install folders and then for the one it got itself, in `~/.veecut/tools`. To use another one, set `VEECUT_FFMPEG` and `VEECUT_FFPROBE`.

## Speech to text

VeeCut turns speech into text on your computer with whisper.cpp. If the model fails on a recording, your edit stays open and VeeCut tries again another way.

Groq is faster, but gets the sound of your recordings. Connect it under **Settings > Connections**, or put a free key from https://console.groq.com/keys in the workspace `.env` as `GROQ_API_KEY=...`. VeeCut does not use a key that is only in your environment, because you set it for some other program.

## Keys and settings

Settings live in `~/.veecut/config.toml`. Set `VEECUT_HOME` to keep them somewhere else.

Voice-overs use the best voice for the language of the script. To always use another one, name it there:

```toml
[speak]
voice = "Rodrigo"
```

An agent may use only the free voices. To let it use the Gemini and ElevenLabs voices you have a key for, which get your script and may charge you:

```toml
[voices]
agents_may_pay = true
```

A workspace `.env` accepts only `GROQ_API_KEY`, `PEXELS_API_KEY`, `GITHUB_TOKEN`, `GEMINI_VOICE_KEY`, `ELEVENLABS_API_KEY`, `PIXABAY_API_KEY` and `FREESOUND_API_KEY`. The last two are kept for compatibility; this build does not use them. A value your shell already set wins, even an empty one. The exception is a key you save in Connections, which VeeCut uses until it closes. Every other key is ignored with a warning that names the key, never its value. VeeCut does not pass these keys to agents.

The keys of model providers are kept apart, in `~/.veecut/agent-keys.env`; [connect one](agents.md#with-a-key) in Studio or with `veecut connect`. A `DEEPSEEK_API_KEY` or `OPENAI_API_KEY` that you set for another program does not count.

Set `VEECUT_HOME`, `VEECUT_HIGGSFIELD`, executable paths and other process settings in your shell before you start VeeCut, not in a workspace `.env`.
