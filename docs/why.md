# Why VeeCut

Facts about other tools were checked on 11 December 2026.

## What VeeCut is

VeeCut Studio is an open-source AI video editor that you drive with a coding agent, by hand, or both. The desktop editor, the `veecut` command line and any MCP agent all edit one project on your computer, and every change can be undone.

## Why not a normal video editor

A normal editor gives you tools and expects you to learn the edit. Kdenlive's own quick start takes you through cuts, a wipe, an effect, keyframes and music, and calls keyframing "the hardest part" ([quick start](https://docs.kdenlive.org/en/getting_started/quickstart.html)). Kdenlive and Shotcut can also transcribe speech on your computer once you install a model ([Kdenlive](https://docs.kdenlive.org/en/effects_and_filters/speech_to_text.html), [Shotcut](https://forum.shotcut.org/t/subtitles-speech-to-text/46306)).

VeeCut starts from a draft. A recipe for your kind of video decides where to cut, when to punch in, where captions go and how loud the music sits. It works by rule from the transcript, the audio and where your face is, so the first cut needs no agent and no language model. Then you give notes in plain words, or change the same project by hand in the desktop editor.

## Why not ask a coding agent to use ffmpeg

An agent can run ffmpeg, but each change then means a new command and a new render. Amaan Ahmad gave agents the same trim-and-captions prompt a week apart and got different flags: "A wrong flag does not throw. It silently produces a file that looks fine until you post it." A commenter added that "move that cut two seconds" means a fresh command to rebuild the file ([DEV Community](https://dev.to/iamaanahmad/i-taught-my-ai-agents-to-edit-video-it-started-with-one-bad-ffmpeg-guess-49on)). A skill that wraps ffmpeg can also break when ffmpeg drops a flag, while its own tests stay green ([example](https://github.com/bradautomates/claude-video/issues/143)).

VeeCut gives the agent a project instead. Each change is an Editor API operation on `project.json`, validated before it is saved and reversible with `veecut undo`. In Studio, the agent renders only when your note asks for a video. Rust draws the picture, and ffmpeg only decodes, encodes and filters audio, so any ffmpeg build works. `veecut qa` checks a render's loudness, true peak and black frames, and `--words` lists words that went missing. Skills change the look as data: a `veecut.toml` look pack becomes ordinary edits you can undo in one step, and VeeCut never runs the scripts a skill carries.

A coding agent with ffmpeg is a bare tool, and VeeCut is the batteries-included distribution around it. It brings the timeline, recipes, renderer, checks, skills and licence-tracked footage, so a small free model only has to run a command, read the result and pass on your notes.

## Why not an agent-first editor in the cloud

Diffusion Studio is open source and lets an agent and a person edit the same project ([site](https://diffusion.studio/), [code](https://github.com/diffusionstudio/editor)). The editor is free, but its own models charge credits for footage analysis and transcription, and unused monthly credits do not roll over. Agent edits through your own Claude or Codex subscription use no credits ([pricing](https://diffusion.studio/pricing)). Hosted editors add other limits: free Opus Clip projects expire after three days ([pricing](https://www.opus.pro/pricing)), and CapCut's privacy policy says it collects video you upload even if you never save or publish it ([privacy policy](https://www.capcut.com/clause/privacy)).

VeeCut keeps your footage and projects on your computer and processes them there. Transcription runs locally with whisper.cpp, which downloads a model the first time, and nothing is paid for or uploaded without you asking. Your footage stays local unless you choose otherwise: a Groq key sends your audio to Groq for faster transcription, and a coding agent sends your prompt and what it reads, such as the transcript, command output and any frame you share, to its model provider. The README's [privacy notes](../README.md#privacy) give the details.

You also choose the agent. Any coding agent that can run `veecut` or connect to its MCP server can drive it, and Studio and `veecut agent` start five directly: OpenCode, Claude Code, Codex, Antigravity and Gemini CLI. With a free model in OpenCode, an edit costs nothing. When an agent cannot run, the error says why, and a fallback agent you list can take over if the project is unchanged. That agent's own model may cost money.

## What VeeCut does not do yet

- It is tested on Apple Silicon Macs. On Windows, live agent edits and Whisper transcription are unverified. There is no Linux download; on Ubuntu you build from source.
- The macOS app is ad-hoc signed, not notarized, so macOS may block it the first time. The Windows executable is unsigned.
- There is no in-app guide or sample video. You start with your own recording.
- Agent edits apply as soon as the agent makes them, with no review step. You check the result and undo what you don't want.
- It edits footage you have and does not generate video.
