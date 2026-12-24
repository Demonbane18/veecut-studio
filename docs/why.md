# How VeeCut compares

VeeCut is a free, open-source video editor that runs on your computer. You edit by clicking, by typing what you want, or through an AI agent, and all three work on the same timeline.

It is young. If you already have an editor you like, this page should help you decide whether VeeCut is worth a try. We read the pages linked below on 25 December 2026, unless a line gives another date.

| | VeeCut | CapCut | DaVinci Resolve | Descript |
| --- | --- | --- | --- | --- |
| Price | Free | Free, or Pro for ₱629 ($19.99) a month | Free, or Studio for $295 once | Free, or from $24 a month ($16 if you pay yearly) |
| Captions from speech | Free, on your computer | Free basic captions on the web, with limits | Studio only | 60 minutes of media a month for free |
| Edit by typing | English, Filipino and Taglish | On a PC, in English | Through an AI assistant, Studio only | With AI credits |

## CapCut

CapCut has phone apps and ready-made templates, and VeeCut has neither. If you edit on your phone, stay with CapCut.

- Pro costs [₱629 a month in the Philippines](https://www.capcut.com/pricing). If your video uses a Pro effect, font or template, [you need Pro to export it, or it gets a watermark](https://www.capcut.com/help/join-capcut-pro-for-exporting).
- Basic automatic captions are [free on the web](https://www.capcut.com/resource/add-subtitles-to-video-for-free). How much you can use depends on your account.
- Its [EditPilot](https://www.capcut.com/tools/edit-pilot) also edits when you type, on a PC. CapCut says to write those requests in English for now.
- Its [privacy policy](https://www.capcut.com/clause/privacy-policy) says CapCut may collect what you import, even if you never save or publish it. VeeCut has no server to send your video to.

## DaVinci Resolve

Resolve is far deeper. For color, sound mixing or visual effects, use Resolve.

- The [free version](https://www.blackmagicdesign.com/products/davinciresolve/studio) exports up to 4K at 60 frames a second. [Subtitles from speech, voice isolation and AI assistants](https://documents.blackmagicdesign.com/SupportNotes/DaVinci_Resolve_Studio_21_Features.pdf) need Studio.
- VeeCut makes the first cut for you, and can [save it for Resolve](studio.md#go-on-in-davinci-resolve-or-final-cut-pro) to go on there. We have not opened such a file in Resolve yet.

## Descript

In Descript you edit a video by editing its text, and it has plans for teams. VeeCut also cuts by words, in **Captions > Words**, but only for one person at a time.

- The [free plan](https://www.descript.com/pricing) has 60 minutes of media a month, 720p with a watermark, and 100 AI credits once.
- The same page lists 25 languages for transcription. Filipino is not one of them.

## An AI agent with a video skill

A skill teaches Claude Code or Codex to edit with FFmpeg. [This one](https://github.com/social-media-skills/video-editing-skill), for example, is free. It cuts silences, ums and retakes on Mac, Windows and Linux, and shows you its list of cuts before it renders. VeeCut's agents don't ask first; you undo what you don't want.

What VeeCut adds is a timeline. You can drag what the agent did, click a caption to fix it, or take back one request. A common change such as bigger captions needs no agent at all.

VeeCut is not the only editor that people and agents can share. [WeftCut](https://github.com/WeftCut/WeftCut), [OpenChatCut](https://github.com/0xsline/OpenChatCut) and [MakeMyClip](https://github.com/MakeMyClip/editor) have a shared timeline too (checked on 23 December 2026), and so does [Diffusion Studio](https://github.com/diffusionstudio/editor) (11 December 2026).

## What VeeCut is better at

- **Everything is free,** also 4K, captions, AI voices and cutting out the background. There is no paid plan.
- **It understands Taglish,** in your recording and in what you type.
- **Your video stays with you.** [Privacy](privacy.md) lists the few things that can leave your computer, and when.
- **It starts from a draft.** Tested rules cut pauses and repeated takes and place the captions, so the same recording gives the same draft.
- **You can see and change how it works.** The code is under the MIT licence.

## What it does not do yet

- There is no phone or tablet app, and no Linux download.
- It is tested on Macs with Apple silicon. Nobody has tried the newest version by hand on Windows.
- The Mac app is not notarized and the Windows file is not signed, so your computer warns you the first time.
- You install FFmpeg yourself.
- There are no ready-made templates to drop your clips into, and no songs that are popular now. The music search finds only music you may use in a published video.
- Text and stickers do not follow a moving object.
- Two people cannot edit the same project together.
- Not every kind of video works equally well yet. The [README](../README.md#any-kind-of-video) says how far each one is, and we have not published a quality score.
- The sample shows a drawing with a generated voice. Try VeeCut on a recording of your own before you judge it.
- Pictures and video made by AI need your own Higgsfield account and its credits.
