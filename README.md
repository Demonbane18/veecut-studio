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

1. [Download VeeCut](https://github.com/Demonbane18/veecut-studio/releases/latest), unzip it and open it. The first time, [your Mac asks you to allow it](docs/install.md#download-for-apple-silicon). On [Windows](docs/install.md#windows) you start it from PowerShell.
2. If VeeCut says that ffmpeg is missing, press **Get it**. That is the free tool that opens and saves video, about 60 MB on a Mac.
3. Press **Try the sample**, then **Make a first cut**. Next, drop in a video of your own.

## Say what should change

Type it in the box under the picture. VeeCut does these by itself, free:

- "cut the pauses and add captions"
- "blur the background"
- "gawing 15 seconds"
- "lagyan ng music tapos big yellow captions"
- "split here", "undo", "export it"

For bigger ideas, connect an AI agent you already use, such as Claude Code, Codex, Antigravity, Grok Build or OpenCode with a free model. A key from DeepSeek, OpenRouter, OpenAI and others works too:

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

| Video | You give it | Look at this before you share it |
| --- | --- | --- |
| Short video | You talking | The opening title it chose |
| Long video | You talking | Names and numbers in the captions |
| Tutorial | A screen recording | Small writing, in a tall version |
| Podcast | A conversation, one to four cameras. It shows whoever speaks | Moments when two people talk at once |
| Best moments | A long video | Where each clip begins and ends |
| Vlog | Your clips, with a song or without | Whether your favorite shot is in it |
| Faceless video | A script | The pictures it found for you |
| Promo | Clips and a few words | Where the lines break |
| Music video | A song and clips | Lyrics it heard by itself, and the crops of a tall version |
| Documentary | A talk and pictures | Which picture came to which line |

Before this version came out we made each kind from real recordings, in the app, by typing, in the terminal and over MCP.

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
- Not tested yet: recording with a real microphone, and footage in 4K, at 60 frames a second or from an iPhone.
- Watch a first cut before you post it. It can miss a pause or cut a word.

## More

[Install](docs/install.md) · [Using the app](docs/studio.md) · [Kinds of video](docs/recipes.md) · [Styles and skills](docs/styles.md) · [Paid AI pictures, video, voices and songs](docs/generate.md) · [How it compares](docs/why.md) · [What is new](CHANGELOG.md) · [How it is built](docs/architecture.md)

Something wrong? Choose **Report a problem** in the app's help menu, or [open an issue](https://github.com/Demonbane18/veecut-studio/issues/new/choose). For a security problem, read [SECURITY.md](SECURITY.md). To help, start with [CONTRIBUTING.md](CONTRIBUTING.md). You don't need to know Rust.

VeeCut is open source under the [MIT licence](LICENSE). Most editing rules come from [Herk Edit Kit](https://github.com/nateherkai/herk-edit-kit) by Nate Herk, and the workflow from [free247editor](https://github.com/riecodes/free247editor) by riecodes. [CREDITS.md](CREDITS.md) names everyone else.
