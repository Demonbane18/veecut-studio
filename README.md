<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="crates/veecut-studio/assets/brand/lockup.svg">
    <img src="crates/veecut-studio/assets/brand/lockup-light.svg" alt="VeeCut Studio" height="64">
  </picture>
</h1>

**Drop in a video of yourself talking. Get back a cut, captioned draft you can edit.**

VeeCut removes pauses and repeated takes, adds captions and punch-ins, then opens the result on a normal timeline. It runs on your computer. You don't need an account, credits or an AI agent.

![VeeCut Studio with a finished draft open](docs/images/studio.png)

**[Download](https://github.com/Demonbane18/veecut-studio/releases)** and press **Try the sample**.

Want help with changes? Connect Claude Code, Codex, OpenCode or another agent and ask in plain words. See what changed, then keep it or undo it.

**Before you start:** tested on Apple Silicon Macs; Windows is early. You need FFmpeg 5.1 or newer. The app isn't notarized, so macOS will ask you to allow it. Your first own recording downloads a 574 MB speech model.

Free and open source under the MIT licence.

## Quick start

1. Install FFmpeg. On a Mac: `brew install ffmpeg`. On Windows: `winget install Gyan.FFmpeg`.
2. Download the newest [release](https://github.com/Demonbane18/veecut-studio/releases), unzip it and open the app. [How to allow it on a Mac](docs/install.md#download-for-apple-silicon), and [how to start it on Windows](docs/install.md#windows).
3. Press **Try the sample**, then **Make a first cut**. The sample needs no speech model and no internet.
4. Play the draft. Check what VeeCut was unsure about under **Needs review**, and change what you want.
5. Press **Export**. The video goes to the `outbox` folder of your workspace, which is `~/Movies/VeeCut` on a Mac.

Now drop in a recording of your own. VeeCut never changes the original file.

You can also [let a coding agent install VeeCut](docs/install.md#install-with-a-coding-agent) or [build it from source](docs/install.md#install-from-source).

## What the first draft does

For a video of you talking, VeeCut:

- cuts long pauses, an "um" or "uh" that stands alone, stutters, false starts and repeated takes, and keeps the last take
- crops to your face and zooms in and out, so no shot in a short video runs past 2.8 seconds
- adds captions timed to your words, clear of your mouth and chin
- opens a short video with a line of yours on screen, when one fits
- lists what it was unsure about, so you can decide

It decides with tested rules, not a language model. The rules read the words, the sound and where your face is, so the same recording gives the same draft. No recipe is right every time: play the draft before you share it.

## What you can do in the editor

- Cut, split, trim and move clips. Search for a spoken line, then play it or cut it.
- Add captions, also to an edit you made by hand.
- Add music and built-in sounds. Music gets quieter while someone speaks.
- Try a style, or only one part of it, such as its captions. Save the look of an edit under your own name. Add skills from a link, a folder or a `.zip`.
- Go back to any of the last 50 saves.
- Export for Shorts, YouTube, a feed or a square post, up to 4K, with the captions as a file and a cover picture. VeeCut then checks the file's size, length, loudness and black frames.
- Go on in DaVinci Resolve or Final Cut Pro. The cuts, layers, sound and captions go along; titles, zooms and effects stay behind, and VeeCut tells you which. We have not opened these files in either editor yet.

[The desktop editor](docs/studio.md) explains each part and lists the keyboard shortcuts.

## Use it from the terminal

The macOS download also holds the `veecut` command. On Windows, `veecut.exe` is both the command and the editor.

```sh
mkdir my-videos && cd my-videos
veecut init                 # makes the folders, your style and the files agents read
cp ~/Movies/take1.mp4 inbox/
veecut edit                 # edits the newest video in inbox/ and renders a draft to outbox/
veecut studio               # opens the same project in the editor
veecut doctor               # shows what is ready and what is missing
```

The editor, the command and your agent all change one project file on your computer, through the same checks, and you can undo any change. [Edit from the terminal](docs/recipes.md#edit-from-the-terminal) goes on from here.

## Ask an agent (optional)

Nothing is connected until you choose it. Open **Connections** in the editor, or run this in a terminal:

```sh
veecut connect claude      # or opencode, codex, antigravity, gemini, hermes, omp
```

Then write what you want, such as "bigger captions" or "cut the part where I cough".

- **What it gets:** your note, the project's text and timing, and any frame it looks at. These go to the company that runs its model. Your video files stay on your computer.
- **What it may do:** change the project through VeeCut. The timeline marks what it changed, and you can undo it. When VeeCut starts Claude Code, Codex or OpenCode, the project is the only thing they can change. Other agents keep their own tools and follow the rules you set in them.
- **What it may not do:** install skills, or spend Higgsfield credits until you allow it. This covers agents that VeeCut starts and VeeCut's MCP tools. An agent you start yourself [also follows its own rules](docs/agents.md#what-an-agent-gets-and-may-do).
- **What it costs:** your own plan with that agent. OpenCode has [free models that need no account](docs/agents.md#edit-for-0).

You can also work the other way round and use VeeCut from your own agent. Run `veecut init` in a folder, or choose **Use in any folder** in the menu of the agent's card in Connections. [Work with a coding agent](docs/agents.md) has the details.

## Kinds of video

| Kind | For | State |
| --- | --- | --- |
| Talking head, short | Reels, TikTok, Shorts | Dependable |
| Talking head, long | YouTube, Facebook feed | Dependable |
| Tutorial | Screen recordings | Dependable |
| Podcast | Podcasts and interviews, one to four cameras | Experimental |
| Clips | A long video into short ones | Experimental |
| Vlog | Trips, days and events, cut to music | Experimental |
| Explainer | Narration over your pictures, no face | Experimental |
| Promo | Launches and ads | Experimental |
| Music video | Songs and lyric videos | Experimental |
| Documentary | A talking head with found footage | Experimental |

Check an experimental draft more closely. [Kinds of video](docs/recipes.md) says what each recipe does.

## Privacy

- Your recordings stay where you put them, and VeeCut processes video, pictures and sound on your computer.
- Speech becomes text on your computer. If you connect Groq, the sound of your recordings goes to Groq.
- If you connect an agent, your notes and what it reads go to the company behind its model.
- Footage search sends your search words. Higgsfield gets your prompt and any start picture, even for a price check.
- VeeCut downloads its models once and a list of community skills from GitHub each day. It sends no crash reports.

[Privacy](docs/privacy.md) has the full list.

## Documentation

| Page | What is in it |
| --- | --- |
| [Install](docs/install.md) | Mac, Windows, source, checking a download, speech to text, keys |
| [The desktop editor](docs/studio.md) | Every panel, export, hand-off, bug reports, shortcuts |
| [Work with a coding agent](docs/agents.md) | Connecting, limits, free models, `veecut agent`, cutting a phrase |
| [Kinds of video](docs/recipes.md) | The recipes, the terminal, found footage and rights, cut-outs, sounds |
| [Styles and skills](docs/styles.md) | Built-in styles, your own mixes, add-on skills, the skills catalog |
| [Higgsfield](docs/generate.md) | Paid pictures, video, voices, songs and sounds; prices, limits |
| [Privacy](docs/privacy.md) | What leaves your computer, and when |
| [Why VeeCut](docs/why.md) | How it compares, and what it does not do yet |
| [Agents in a workspace](docs/harnesses.md) | Which agent reads which file, and what was verified |
| [Architecture](docs/architecture.md) | The project model, the Editor API, every command |
| [Model evaluation harness](docs/evaluation.md) | Testing agents and models on real edits |

## Contributing

You can help without knowing Rust: better editing rules, styles, test recordings with a clear licence, and reports of drafts that went wrong. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).

To report a problem, open **Shortcuts** in the editor, press **Copy details for a bug report** and [open an issue](https://github.com/Demonbane18/veecut-studio/issues/new/choose). For a security problem, follow [SECURITY.md](SECURITY.md). The [changelog](CHANGELOG.md) lists what is new.

## Licence and credits

VeeCut Studio is under the [MIT licence](LICENSE).

Most editing rules come from [Herk Edit Kit](https://github.com/nateherkai/herk-edit-kit) by Nate Herk. The workflow follows [free247editor](https://github.com/riecodes/free247editor) by riecodes, and the editor takes ideas from [OpenCut](https://github.com/OpenCut-app/OpenCut). The documentary edit uses the ideas and published measurements of NextPhase Editor V1, and several styles adapt Final Phase's skills. The skills catalog comes from [awesome-claude-video-skills](https://github.com/zhuyansen/awesome-claude-video-skills). [CREDITS.md](CREDITS.md) names everyone, with fonts, models, libraries and licences.
