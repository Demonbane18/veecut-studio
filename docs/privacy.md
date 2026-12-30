# Privacy

VeeCut works on your computer and has no account. This page lists what leaves it, and when.

## What stays on your computer

- Your recordings stay where you put them. VeeCut never modifies `inbox/`; drafts and finals go to `outbox/`.
- Video, pictures and sound are processed on your computer.
- Speech is turned into text on your computer, unless you connect Groq.
- Voice-overs are made on your computer, unless you pick a voice of Gemini, ElevenLabs or Higgsfield. A recording of your own voice stays in `~/.veecut/voices`, and no service ever gets it.
- Voice-overs you record stay in the project's `media/` folder. The microphone is open only while you record. `veecut record` works only in a terminal and never for an agent.
- Crash logs stay in `~/.veecut/logs`. VeeCut sends nothing by itself. **Report a problem** copies the details and opens the page where you can paste them.
- `veecut init` keeps `.env`, `inbox/`, `outbox/`, `my-sounds/`, `footage/` and `.veecut/find/` out of git with a `.gitignore`.

## What leaves it, and when

| When | What is sent | To |
| --- | --- | --- |
| You connect Groq in **Connections**, or put its key in the workspace `.env` | The sound of your recordings, each time VeeCut turns speech into text | Groq |
| You put a Gemini or ElevenLabs key in the workspace `.env` and pick one of their voices | The words of the voice-over. On Gemini's free tier, Google may use them to improve its products. Agents cannot pick one until you allow it | Google or ElevenLabs |
| You connect a coding agent and send it a note | Your note and what the agent reads: the project's text and timing, such as the transcript, command output, and any frame it looks at or you share | The company behind the agent's model |
| You connect a model provider with your key | The key, to check it, and again when the provider refuses a request. Then the same as for a coding agent, whenever the provider gets a request | That provider |
| You check a price or generate a picture, video, song or sound with Higgsfield | Your prompt, and a start picture or video if you add one, **even when you only check the price** | Higgsfield |
| You ask the price of a Higgsfield voice, or have it read | The words of the voice-over, **even when you only check the price**. Agents can check it once you connect Higgsfield, and spend nothing until you allow it | Higgsfield, and ElevenLabs behind it |
| You use `--generate-pictures` or **Make pictures with Higgsfield** | Script text, not your narration or local pictures | Higgsfield |
| You search for footage, music or sounds (`veecut find`, `veecut fetch`, `veecut edit --find`, `veecut do "find pictures"`, Studio's **Stock**, **Find free ones** and **Find pictures**) | Your search words. VeeCut downloads the files you choose and uploads nothing | The providers searched, and Wikipedia for what the names mean and for pictures of the things |

A request goes to one connected agent. When that one can't work, the next one you connected gets it too.

Studio starts no agent and asks Higgsfield, Pexels or Groq nothing until you connect it. A `GROQ_API_KEY` that you set for another program does not count.

## What VeeCut downloads

- FFmpeg, when you press **Get it** or run `veecut doctor --ffmpeg`: for a Mac from [Martin Riedl's build server](https://ffmpeg.martin-riedl.de), for Windows from [Gyan Doshi's builds](https://github.com/GyanD/codexffmpeg) on GitHub. VeeCut checks each file against a checksum it carries
- the speech model (574 MB) and the cut-out model (about 26 MB), the first time each is needed
- the voices, only after you agreed (an agent VeeCut starts cannot agree for you): 68 MB for English, 2.0 GB for Filipino and seven more languages. The second one includes llama.cpp's `llama-server`, the program that runs them. It answers only VeeCut and stops when the voice-over is done
- the skills catalog from GitHub, once a day; `auto_sync_hours = 0` under `[skills]` in `~/.veecut/config.toml` turns that off
- the skills and styles you install or add from a link
- found footage and generated media, when you ask for them

## Keys

The Pexels and Groq keys you enter in Connections go into the workspace's `.env` file. VeeCut does not pass them to agents. [Keys and settings](install.md#keys-and-settings) lists the ones it reads.

A key for a model provider, such as DeepSeek or OpenAI, works in all your workspaces and is kept in `~/.veecut/agent-keys.env`. Only OpenCode gets it, in a run for that provider. The file is plain text that your user account can read, like the sign-ins that coding agents keep. **Disconnect** removes the key.

**Keys in the `.env` of a workspace someone sent you are theirs.** VeeCut uses them, so what you send with them goes to their account: a script to their ElevenLabs, a recording to their Groq. Delete the lines, or put your own keys there.

VeeCut never reads a script, lines or lyrics from a hidden file such as `.env`, so its keys cannot end up in a video or at the company behind a voice.

**An agent with file tools of its own may still be able to read these files.** Its own permission settings decide. OpenCode, Claude Code, Grok Build and Qwen Code cannot, when VeeCut starts them; Codex can. See [what an agent gets and may do](agents.md#what-an-agent-gets-and-may-do).
