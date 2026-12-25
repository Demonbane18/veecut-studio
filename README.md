<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="crates/veecut-studio/assets/brand/lockup.svg">
    <img src="crates/veecut-studio/assets/brand/lockup-light.svg" alt="VeeCut Studio" height="64">
  </picture>
</h1>

**VeeCut is a free video editor for your computer. Click to edit, or type what you want in English or Taglish.**

It runs on your own machine, so there is no account and no watermark. Drop in a video and it makes the first cut for you.

![An edit in VeeCut Studio: captions, a title, stickers, transitions and music on the timeline](docs/images/studio.png)

## Get it

1. Install FFmpeg, the free tool VeeCut uses to open and save video. On a Mac: `brew install ffmpeg` (with [Homebrew](https://brew.sh)). On Windows: `winget install Gyan.FFmpeg`.
2. [Download VeeCut](https://github.com/Demonbane18/veecut-studio/releases/latest), unzip it and open it. The first time, [your Mac asks you to allow it](docs/install.md#download-for-apple-silicon). On [Windows](docs/install.md#windows) you start it from PowerShell.
3. Press **Try the sample**, then **Make a first cut**. Next, drop in a video of your own.

## Say what should change

Type it in the box under the picture. VeeCut does these by itself, free:

- "cut the pauses and add captions"
- "blur the background"
- "gawing 15 seconds"
- "lagyan ng music tapos big yellow captions"

For bigger ideas, connect an AI agent you already use, such as Claude Code, Codex or OpenCode:

- "make the middle part funnier"

Compare before and after. One Undo takes the whole request back.

![Typing a request in Taglish, then comparing the edit before and after](docs/images/prompt.gif)

## What is in it

- **Cut:** split, trim, crop, speed, freeze, reverse, stabilize a shaky shot, or cut by selecting words
- **Captions:** written from what you say, in moving styles, with `.srt` files in and out
- **Voice and sound:** AI voices in English and Filipino, voice-over, noise cleanup, music, sound effects, cuts on the beat
- **Text and stickers:** titles, name tags, labels, and 178 stickers you can search in English or Tagalog
- **Effects and transitions:** VHS, glow, light leak, neon, crossfade, slide, spin, zoom
- **Looks:** color filters, your own `.cube` files, and styles for the whole video
- **Background and skin:** blur what is behind you, remove it, use a green screen, or smooth your skin
- **Export:** TikTok, YouTube, feed or square, up to 4K, or only the sound

![Captions, text, effects, transitions, filters and stickers in VeeCut](docs/images/tabs.png)

## Any kind of video

Give VeeCut what you have. It makes a first cut, and you change the rest.

| Video | You give it | State |
| --- | --- | --- |
| Short video | You talking | STATUS |
| Long video | You talking | STATUS |
| Tutorial | A screen recording | STATUS |
| Podcast | A conversation, one to four cameras. It shows whoever speaks | STATUS |
| Best moments | A long video | STATUS |
| Vlog | Your clips, with a song or without | STATUS |
| Faceless video | A script | STATUS |
| Promo | Clips and a few words | STATUS |
| Music video | A song and clips | STATUS |
| Documentary | A talk and pictures | STATUS |

![The first screen, with the ten kinds of video](docs/images/start.png)

## Use it from a terminal or your own agent

```sh
veecut init my-videos && cd my-videos      # makes a folder for your videos
veecut edit ~/Movies/take1.mp4             # makes the first cut and a draft
veecut do "cut the pauses and add music"   # the same requests as in the app
veecut render --final                      # saves the video in outbox/

veecut mcp                                 # the same tools for agents, over MCP
```

Agents you open in that folder find VeeCut by themselves. [Work with an agent](docs/agents.md) and [edit from the terminal](docs/recipes.md#edit-from-the-terminal) have more.

## What leaves your computer

- Your videos stay with you. Editing, captions and the free voices all run on your computer.
- When you search for free pictures or music, your search words go to those sites.
- An agent or paid service gets something only after you connect it. [Privacy](docs/privacy.md) says what.

## Before you start

- We test on Macs with Apple silicon. Windows is early, and nobody has tried the newest version there by hand.
- The app is not notarized by Apple, and the Windows file is not signed.
- Some tools download a model once: 574 MB to hear speech, 68 MB for English voices, 2.0 GB for Filipino and other voices, 26 MB to find people in the picture.
- Watch a first cut before you post it. It can miss a pause or cut a word.

## More

[Install](docs/install.md) · [Using the app](docs/studio.md) · [Kinds of video](docs/recipes.md) · [Styles and skills](docs/styles.md) · [AI pictures and video](docs/generate.md) · [How it compares](docs/why.md) · [What is new](CHANGELOG.md) · [How it is built](docs/architecture.md)

Something wrong? Choose **Report a problem** in the app's help menu, or [open an issue](https://github.com/Demonbane18/veecut-studio/issues/new/choose). For a security problem, read [SECURITY.md](SECURITY.md). To help, start with [CONTRIBUTING.md](CONTRIBUTING.md). You don't need to know Rust.

VeeCut is open source under the [MIT licence](LICENSE). Most editing rules come from [Herk Edit Kit](https://github.com/nateherkai/herk-edit-kit) by Nate Herk, and the workflow from [free247editor](https://github.com/riecodes/free247editor) by riecodes. [CREDITS.md](CREDITS.md) names everyone else.
