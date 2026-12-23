# Why VeeCut

Facts about other tools were checked on 11 December 2026, unless a line gives another date.

## What VeeCut is

You drop in a video of yourself talking and get back a cut, captioned draft that you can edit. VeeCut Studio makes that first cut from tested rules, on your own computer. It is open source, and you need no account, credits or AI agent.

The draft opens on a normal timeline in the desktop editor. You can change it by hand, or connect a coding agent and ask in plain words. Both work on one project file, and every change can be undone.

A timeline that people and agents share is not special to VeeCut. [WeftCut](https://github.com/WeftCut/WeftCut), [OpenChatCut](https://github.com/0xsline/OpenChatCut) and [MakeMyClip](https://github.com/MakeMyClip/editor) have one too (checked on 23 December 2026).

## Why not a normal video editor

A normal editor gives you tools and expects you to learn the edit. Kdenlive's own quick start takes you through cuts, a wipe, an effect, keyframes and music, and calls keyframing "the hardest part" ([quick start](https://docs.kdenlive.org/en/getting_started/quickstart.html)). Kdenlive and Shotcut can also transcribe speech on your computer once you install a model ([Kdenlive](https://docs.kdenlive.org/en/effects_and_filters/speech_to_text.html), [Shotcut](https://forum.shotcut.org/t/subtitles-speech-to-text/46306)).

VeeCut starts from a draft. A recipe for your kind of video decides where to cut, when to punch in, where captions go and how loud the music sits. It works by rule from the transcript, the audio and where your face is, so the first cut needs no agent and no language model. If you want to go on in a bigger editor, VeeCut saves the edit for DaVinci Resolve or Final Cut Pro.

## Why not ask a coding agent to use ffmpeg

An agent can run ffmpeg, but each change then means a new command and a new render. Amaan Ahmad gave agents the same trim-and-captions prompt a week apart and got different flags: "A wrong flag does not throw. It silently produces a file that looks fine until you post it." A commenter added that "move that cut two seconds" means a fresh command to rebuild the file ([DEV Community](https://dev.to/iamaanahmad/i-taught-my-ai-agents-to-edit-video-it-started-with-one-bad-ffmpeg-guess-49on)). A skill that wraps ffmpeg can also break when ffmpeg drops a flag, while its own tests stay green ([example](https://github.com/bradautomates/claude-video/issues/143)).

VeeCut gives the agent a project instead. Each change is an Editor API operation on `project.json`, validated before it is saved and reversible with `veecut undo`. In Studio, the agent renders only when your note asks for a video. Rust draws the picture, and ffmpeg only decodes, encodes and filters audio, so any ffmpeg build from version 5.1 on works. `veecut qa` checks a render's loudness, true peak and black frames, and `--words` lists words that went missing. Skills change the look as data: a `veecut.toml` look pack becomes ordinary edits you can undo in one step, and VeeCut never runs the scripts a skill carries.

The timeline, recipes, renderer, checks, styles and licence-tracked footage come with VeeCut, so a small free model only has to run a command, read the result and pass on your notes.

## Why not an agent-first editor in the cloud

Diffusion Studio is open source and lets an agent and a person edit the same project ([site](https://diffusion.studio/), [code](https://github.com/diffusionstudio/editor)). The editor is free, but its own models charge credits for footage analysis and transcription, and unused monthly credits do not roll over. Agent edits through your own Claude or Codex subscription use no credits ([pricing](https://diffusion.studio/pricing)). Hosted editors add other limits: free Opus Clip projects expire after three days ([pricing](https://www.opus.pro/pricing)), and CapCut's privacy policy says it collects video you upload even if you never save or publish it ([privacy policy](https://www.capcut.com/clause/privacy)).

VeeCut keeps your footage and projects on your computer and processes them there. Transcription runs locally with whisper.cpp, which downloads a model the first time, and nothing is paid for or uploaded without you asking. If you connect Groq for faster transcription, your audio goes to Groq. If you connect a coding agent, your prompt and what it reads, such as the transcript, command output and any frame you share, go to its model provider. [Privacy](privacy.md) gives the details.

You also choose the agent, and none is chosen for you. Studio and `veecut agent` start OpenCode, Claude Code, Codex, Antigravity, Hermes, oh-my-pi and Gemini CLI, and any other agent that speaks the Agent Client Protocol. Any coding agent that can run `veecut` or connect to its MCP server can drive it too. With a free model in OpenCode, an edit costs nothing. When an agent cannot run, the error says why, and a fallback agent you list can take over if the project is unchanged. That agent's own model may cost money.

## What VeeCut does not do yet

- The macOS app is not notarized. It is ad-hoc signed, so macOS may block it the first time. The Windows executable is unsigned.
- There is no Linux download. On Ubuntu you build from source.
- It is tested on Apple Silicon Macs. On Windows, live agent edits and local transcription are unverified.
- There is no published quality score for the recipes. Seven of the ten kinds of video are experimental.
- There is no demo with a real face. The sample's presenter is a drawing with a generated voice, so try VeeCut on a recording of your own before you judge it.
- You cannot add or lock tracks by hand. You can mute and hide them.
- Agent edits apply as soon as the agent makes them, with no step to approve them first. The timeline marks what changed, **Compare** shows before and after, and you undo what you don't want.
- We have not opened the files for DaVinci Resolve and Final Cut Pro in either editor yet.

VeeCut can make pictures and video too, but only with your own Higgsfield account and its credits, once you [connect it](generate.md).
