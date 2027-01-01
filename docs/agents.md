# Work with a coding agent

VeeCut makes the first cut and lets you edit by hand without any agent. Connect one if you want to ask for changes in plain words, such as "bigger captions" or "cut the part where I cough".

## Connect an agent

Nothing is connected until you choose it. Until then VeeCut starts no agent, not even to check it.

In Studio, open **Connections** in Settings, the gear at the top right. Press **Connect** on a card, read what the agent gets, what it may do and what it costs, then agree. If something is missing or signed out, the card says what to do.

In a terminal:

```sh
veecut connect claude      # or opencode, codex, antigravity, grok, qwen, gemini, hermes, omp
veecut connect deepseek    # or another provider you have a key for, see below
veecut connect             # what is connected, and who else could be
veecut disconnect claude   # stop using one; its own sign-in stays
```

`veecut connect NAME` checks that agent and runs its own sign-in in your terminal when it is signed out. `--login` runs the sign-in again. VeeCut never runs an installer.

### Who gets a request

There is no fixed default. A request goes to the first connected agent that can work, in the order you connected them. If that agent is signed out, at its limit or without its model, the next one goes on. To put another one first, choose it behind the agent's name in the prompt box, or press **Use first** on its card.

The next agent starts only while the project is unchanged, so no edit is made twice. It uses its own model, which may cost money, and gets the same request, including a frame you shared.

### With a key

You can also pay a model provider directly. Paste your key under **With a key** in Connections, or run `veecut connect deepseek` and paste it there. VeeCut asks the provider whether the key is good before it saves it. [OpenCode](https://opencode.ai) does the work, so it has to be installed; you need no OpenCode account.

| Name | Provider |
| --- | --- |
| `deepseek` | [DeepSeek](https://platform.deepseek.com/api_keys) |
| `openrouter` | [OpenRouter](https://openrouter.ai/settings/keys) |
| `openai` | [OpenAI](https://platform.openai.com/api-keys) |
| `anthropic` | [Anthropic](https://platform.claude.com/settings/keys) |
| `google` | [Google AI Studio](https://aistudio.google.com/apikey) |
| `xai` | [xAI](https://console.x.ai) |
| `mistral` | [Mistral](https://console.mistral.ai/api-keys) |
| `kimi` | [Moonshot, for Kimi](https://platform.kimi.ai/console/api-keys) |
| `glm` | [Z.ai, for GLM](https://z.ai/manage-apikey/apikey-list) |
| `alibaba` | [Alibaba Model Studio, for Qwen](https://modelstudio.console.alibabacloud.com/) |

The provider bills your key for every request. That is why a provider comes after your other agents and works only when none of them can, unless you put it first. VeeCut starts on a recent model that costs little; you can pick any other in the prompt box, with its price beside it. Disconnect removes the key from this computer.

For a provider that is not in the list, sign in to it in OpenCode itself with `opencode auth login`. Its models then show under OpenCode.

## What an agent gets and may do

It gets your note, the project's text and timing, and any frame it looks at. These go to the company that runs its model. Your video files stay on your computer.

It may change the project through VeeCut, and you can undo that. When you ask for something in every video from now on, it also writes that to your `my-style.toml` or `my-rules.md`. Undo does not take that back; change it in those files. What else it can do depends on the agent:

- Claude Code, Codex, OpenCode, Grok Build and Qwen Code, when VeeCut starts them, can change nothing else. The same goes for a provider with a key. They can read files in your workspace. Codex and Grok Build can read others on your computer too.
- Antigravity, Gemini CLI, Hermes, oh-my-pi and any other agent have tools of their own and follow the rules you set in them.

An agent that VeeCut starts, or that works through VeeCut's MCP tools, also cannot:

- spend Higgsfield credits, for pictures, video, voices, songs or sounds, until you turn on **Agents may spend credits** on the Higgsfield card (or set `agents_may_spend = true`)
- use a Gemini or ElevenLabs voice, which gets your script and may charge you, until you set `agents_may_pay = true` under `[voices]` in `~/.veecut/config.toml`
- download a voice, when VeeCut started it: it has nobody to ask. Your own agent asks you first
- record from your microphone
- install, add, update or remove skills
- use a file from outside the workspace through VeeCut: a video, a picture, a sound, subtitles, a text, or a link that leads out. Put what it should use in `inbox/`
- open a project outside the workspace, or make a new workspace
- take the words of a video from a hidden file such as `.env`. VeeCut starts no agent in a workspace with a link that leads to such a file or to a place with your keys
- write files outside the workspace through VeeCut, or over your recordings and your own sounds
- approve the rights of found footage

The styles and skills of a workspace are add-ons. Claude, Codex and OpenCode, when VeeCut starts them, are given only the ones you name in the request and the ones already on the edit, so what is installed never decides how your video looks. They can still list the others, to suggest one. When you name one, the prompt box lists what goes with it. `veecut skills recommend --for NAME` does the same in a terminal, and `veecut agent "..." --skill NAME` picks one for a run. Other agents, and one you start yourself, are asked to do the same, but VeeCut cannot enforce it there.

**These limits stop a mistaken or misled agent, not a hostile one.** If you start an agent yourself and it runs `veecut` in its own shell, VeeCut cannot tell its commands from yours, and that agent's own permission settings decide.

## Free hand

By default an agent designs with what VeeCut has: its texts, shapes, effects and transitions. With **Free hand** it can make its own. It writes a graphic as a web page and turns it into a transparent clip with [HyperFrames](https://github.com/heygen-com/hyperframes), prepares media with ffmpeg or studies a song with a Python script. The result comes in as a normal clip that you can move, trim and undo. Recipes and styles become suggestions.

It is off until you turn it on: click the agent's name in the prompt box, or set `free_hand = true` under `[agent]` in `~/.veecut/config.toml`. `veecut agent "..." --free-hand` turns it on for one run.

- It works with Claude, Codex and OpenCode, on a Mac. Only there can VeeCut lock your files so far.
- It needs Node 22.19 or newer for HyperFrames, and `uv` for Python scripts. HyperFrames downloads itself and a browser on first use, about 200 MB, into VeeCut's folder and `~/.cache/hyperframes`.
- What it makes, with its source, stays in the edit's `free-hand/` folder.
- A strong model makes the difference here. A designed graphic also takes many more steps than an edit, so it uses more of your plan.

With a free hand the agent runs real programs on your Mac. macOS holds it and everything it starts to the workspace, temporary folders, its own sign-in and VeeCut's downloads. It cannot change:

- `inbox/`, `my-sounds/` and any file an edit uses
- your other edits, when the request is about one
- settings that later start programs: git, agent and editor files of the workspace, your shell files, VeeCut's `config.toml`
- the rest of your home folder

It cannot read `.env`, SSH and cloud keys, mail, messages or Safari, so it does not have your Pexels or Groq key either. It can still read other files on your Mac and use the internet. **Turn it on only with footage and skills you trust**, and turn it off when you are done.

## Use VeeCut from your own agent

`veecut init` prepares a workspace so that agents find VeeCut there. It copies the VeeCut skill into `.agents/skills/veecut/` and `.claude/skills/veecut/` and writes `AGENTS.md`, `CLAUDE.md` and `GEMINI.md`. It also registers `veecut mcp` as an MCP server where each agent looks for one: `.mcp.json` (Claude Code, Qwen Code), `.codex/config.toml` (Codex), `.gemini/settings.json` (Gemini CLI), `opencode.json` (OpenCode), `.grok/config.toml` (Grok) and `.pi/mcp.json` (pi).

VeeCut owns one block or one entry in each of these files and keeps everything else you wrote. Your agent still asks you to trust the folder or approve the server; VeeCut never answers that for you. `veecut connect` shows the state of these files, and [Coding agents in a VeeCut workspace](harnesses.md) lists which agent reads which file and what was checked against the real program. Workflow and reference paths are relative to the loaded `SKILL.md` directory, never the workspace root.

To use VeeCut from an agent in **any folder**, connect it in Studio, choose **Use in any folder** in the menu (three dots) of its card. Studio shows the entry first, then adds or removes it with the agent's own command, or lets you copy it. This works for Claude Code, Codex, OpenCode, Antigravity and Hermes.

## Edit for $0

OpenCode with a free model needs no account:

1. Run `veecut init` in your videos folder and put a recording in `inbox/`.
2. Run `opencode` in that folder.
3. Type `/models`, type `free` and pick Hy4.1 flash Free (or another free model).
4. Say "edit this" (or "edit mo to"). Then give notes: "bigger captions", "cut the part where I cough", "ok na".

You can write notes in English, Tagalog or Taglish. VeeCut suits free models because the recipes do the heavy work: a small model only has to run a command, read the result and pass on your notes. Notes you repeat become rules in `my-rules.md`, so you do not have to say them twice.

If a run ends with "OpenCode is not signed in, or its saved sign-in was rejected" and OpenCode said "Invalid credential", OpenCode has an old OpenCode Console key stored. Run `opencode auth list`, then `opencode auth logout` for that provider, or sign in again with `veecut connect opencode --login`.

Antigravity CLI works with a free Google account. [Install Antigravity CLI](https://antigravity.google/download) and run `veecut connect antigravity` (or `agy` once) to sign in. Then use it in Studio, or run `veecut agent "edit this" --with antigravity` in the workspace. VeeCut allows `veecut` commands for its own Antigravity runs and leaves `~/.gemini/antigravity-cli/settings.json` alone; your saved rules still apply. If the agent tries another shell command that no rule allows, Antigravity ends the run and VeeCut reports the command. VeeCut defaults to Gemini 4 Hydrogen (Medium), which has a [weekly quota on the free plan](https://antigravity.google/pricing).

<details>
<summary>Which OpenCode models were free on 2026-12-30, and who keeps your prompts</summary>

OpenCode's free models change. On 2026-12-30 the free list had Hy4.1 flash Free, DeepSeek V4.1 Flash Free, MiMo-V2.6-Flash Free, Muse Ember 1.1 Free, Nemotron 3.5 Super VL and Lightning Free, Flint 1.1 Free, Iceman Free and Big Pickle.

Some of the others may keep your prompts or use them for training ([OpenCode's privacy notes](https://opencode.ai/docs/console/models#privacy)); the model list in VeeCut says which. Hy4.1 flash Free and DeepSeek V4.1 Flash Free are zero-retention, also when we read OpenCode's notes again on 2026-12-30. VeeCut picks only these two by itself.

Free models have a usage limit that OpenCode doesn't publish. When it runs out, your next connected agent goes on, or VeeCut stops the run and says so. `veecut connect` says which model a run would use.

</details>

## Other agents

**Claude Code.** Run `claude` in the workspace and say "edit this". It reads `CLAUDE.md` and the skill in `.claude/skills/veecut/`.

**Codex.** Run `codex` in the workspace and say "edit this". It reads `AGENTS.md`, which points at the skill in `.agents/skills/veecut/`. Codex runs commands in a macOS sandbox that blocks the GPU, so inside Codex VeeCut transcribes on the CPU (slower, same result).

**OpenCode** 1.x and 2.x both work. VeeCut talks to them over the [Agent Client Protocol](https://agentclientprotocol.com/protocol/v1/overview.md) (ACP). Without Free hand it gives OpenCode no shell, only VeeCut's tools and reading files. A provider with a key runs the same way.

**Grok Build.** Install it with `curl -fsSL https://x.ai/cli/unified/install.sh | bash`, then run `veecut connect grok`. It works with a Grok account; the [free plan](https://grok.com/pricing) has a limited number of requests. VeeCut talks to it over ACP and gives it no shell, only VeeCut's tools and reading files. We checked it with the real program and a stand-in for its model, not with an account.

**Qwen Code.** Install it with `npm install -g @qwen-code/qwen-code`, run `qwen` once and type `/auth` to choose a plan or a key, then run `veecut connect qwen`. Its free tier ended in April 2026. Read the rules of your plan: [Alibaba's Coding Plan](https://www.alibabacloud.com/help/en/model-studio/coding-plan), for one, is for coding tools and rules out automated scripts and batches. VeeCut starts Qwen Code once for each request you send. VeeCut talks to it over ACP and gives it no shell either. It does not start in a workspace with a `.qwen` folder or with other settings in `.env`, because those could let it run programs. We checked it the same way as Grok Build.

**Hermes Agent.** Pick its provider with `hermes model`, then connect it in Studio or run `veecut connect hermes`. VeeCut talks to it over ACP (`hermes acp`). ACP support is a separate part of Hermes; when it is missing, the check shows the command that adds it. Hermes keeps its own tools and rules, and VeeCut cannot check its provider before a run starts.

**oh-my-pi.** Install it with `bun install -g @oh-my-pi/pi-coding-agent` and sign in with `omp login`. Then connect it in Studio or run `veecut connect omp`. VeeCut talks to it over ACP (`omp acp`) and gives it VeeCut's tools for that session. omp keeps its own settings, skills and providers, and `--model` takes any model ID omp knows. VeeCut cannot check omp's sign-in; the first run shows it.

**Gemini CLI** is the older route. Google [announced the move to Antigravity in May 2026](https://developers.googleblog.com/an-important-update-transitioning-gemini-cli-to-antigravity-cli/) and ended Gemini CLI access for AI Pro and Ultra subscribers and free individual Code Assist users on June 18. If you still have access, run `gemini` in the workspace. It reads `GEMINI.md`, which imports `AGENTS.md`. A run that VeeCut starts trusts the folder for that run only, and only when `.gemini/` and `.env` hold nothing but what VeeCut writes. With settings of your own there, run `gemini` in the folder once and answer its trust question.

**Any other agent that speaks ACP** over stdio can run the same way. Put its command in `~/.veecut/config.toml` and use `--with acp`:

```toml
[agent]
acp = ["opencode", "acp"]
```

## Ask from the terminal

`veecut agent "edit this"` hands a request to an agent without opening it. It uses the first connected one that can work. If none is connected, it names the choices and stops. Use `--with claude`, or any other name that `veecut connect` takes, to pick one for this run. Another connected agent still goes on if that one can't work; `--no-fallback` prevents it.

The reply prints as it arrives, and each step the agent takes (reading the project, running `veecut ops`, rendering) prints as one line on stderr. Add `--log` to see everything the agent prints. When an agent cannot work, the error says why and what to do: not installed, not signed in, at a usage limit, or without its model.

Ctrl+C stops the agent and everything it started, such as a first cut or a shell that waits for one. A first cut that was not finished leaves no project behind. No project change is rolled back; saved edits remain undoable.

At the end VeeCut says which model answered, when the agent tells, and how many changes there were. `veecut undo --times 3 -p SLUG` takes back three at once.

With `-p`, the request is about that project. A command of the agent that names no project works on it, as it does for a note from Studio.

### Model and effort

```sh
veecut agent "bigger captions" --with opencode --model opencode/hy4-flash-free --effort high
veecut agent "bigger captions" --with claude --model haiku --effort low
veecut agent "bigger captions" --with codex --model gpt-5.6-luna --effort low
veecut agent "bigger captions" --with antigravity --effort high
veecut agent "bigger captions" --with gemini --model gemini-2.5-flash
veecut agent --models --with opencode
```

`--models` without `--with` lists the models of every connected agent. Studio saves your choice per agent in `~/.veecut/config.toml`:

```toml
[agent.selection.opencode]
model = "opencode/hy4-flash-free"
effort = "high"

[agent.selection.claude]
model = "haiku"
effort = "low"
```

Omit `effort` to use the agent's default. When one of OpenCode's free models that you saved is no longer offered, VeeCut goes on with a free one that keeps no prompts. It never replaces any other model, nor one you name with `--model`; then it asks you to pick another. Custom command overrides take precedence and run as written.

**Claude's `ultracode` effort is the most expensive choice, roughly five times the tokens of a normal run.** It enables Claude's workflow planner, uses `max` effort, allows `Workflow` in headless mode and requires a model that supports `xhigh`.

<details>
<summary>Model lists, defaults and token counts</summary>

- Codex, OpenCode, Antigravity, Grok Build, Qwen Code and providers with a key get their models from the installed CLI. For Codex, `veecut agent --models --with codex` uses the visible IDs in `codex debug models`. An external chat's model list can differ. In Studio, **Advanced** accepts an exact custom ID. Studio warns if Codex didn't list it and never substitutes a different version. If discovery fails, VeeCut shows built-in suggestions.
- `--model default` uses a free model that keeps no prompts for OpenCode (Hy4.1 flash Free, else DeepSeek V4.1 Flash Free), a recent model that costs little for a provider with a key, Gemini 4 Hydrogen (Medium) for Antigravity, and the CLI's choice for other agents.
- `--effort default` uses the CLI's effort for that model; Gemini CLI has no effort flag.
- Antigravity reports tokens, not account plan or actual charges.
- Reported first-request input counts the first model request's input, including cache reads and writes once. It is separate from cumulative run tokens and stays unknown when unreported.

</details>

<details>
<summary>What a run started by VeeCut can see of your own agent setup</summary>

These runs keep the workspace's instructions and skills and leave out unrelated user context where each CLI supports it. Existing OAuth sign-ins stay intact; VeeCut does not rewrite global agent settings.

- Claude and Codex skip user settings and config and get VeeCut's MCP server explicitly; Codex omits the global skill catalog.
- OpenCode gets VeeCut's MCP server and the workspace's own skills, and no other settings: not the workspace's, and not yours in `~/.config/opencode`, `~/.opencode` or `OPENCODE_*` variables. Its sign-in data is untouched.
- Model and provider defaults you set in those agents may not apply.
- Antigravity keeps global settings and gets `command(veecut)` allowed for that run only.
- Grok Build and Qwen Code keep their own settings, except that they cannot run commands, search or change files by themselves.
- VeeCut does not pass the API keys saved in the workspace to agents. The key of a model provider goes only to OpenCode, in a run for that provider.

See [per-run context limits](architecture.md#per-run-agent-context) for details. These restrictions do not change an agent you start yourself.

When OpenCode reports an exhausted free allowance or an unavailable model, VeeCut stops the run and shows the provider problem. Free access can take a day or more to return. Errors that OpenCode writes only to its private log cannot trigger this early stop; the [evaluation harness](evaluation.md) still enforces its deadline.

</details>

## Simple edits without an agent

`veecut do` makes common changes by itself, in English or Taglish, with no agent, sign-in or internet:

```sh
veecut do                                  # what would help this edit most
veecut do "cut the pauses and make it 30 seconds"
veecut do "lagyan ng music tapos lakihan ang captions"
veecut do cut_pauses pace=tight            # the same by name; veecut do --list shows them all
veecut do "long pauses lang ang tanggalin" # cut_pauses pace=calm, about 1.5 seconds or longer
veecut do "cut less"                       # bring back short, quiet gaps without restoring words
veecut do "full screen yung video"         # put the captions back on the recording
veecut do "blur the names"                 # names on a screen recording; also links, emails, phone numbers
veecut do hide_text text="Maria Santos, Order 1234"   # words as they are on the screen
veecut do "blur the background" from=0:16 to=0:26    # inputs go with both
```

Each request is one step to undo. When it does not understand all of a request it changes nothing and says what is wrong with it, such as a file that is not there, or names the closest actions; `veecut agent` can try the rest. Agents reach the same through the MCP tools `do` and `actions`.

## Cutting a phrase

In Studio, open **Captions > Words** (Cmd+Shift+F on a Mac, Ctrl+Shift+F elsewhere). It shows everything that is said in the edit as text. Search for words and press Enter to go through the matches, Shift+Enter to go back, or drag over words to select them. The blue band on the timeline shows the exact part you chose.

- **Play** includes a little sound on either side and stops automatically.
- **Cut** takes the words out of every track, and the message says how much shorter the edit is. Undo brings them back. To change only the lettering, use **Fix** instead.
- **Ask** quotes the words and their time in the prompt box. Type your request and check it before sending. Nothing is sent when you select words.

From the terminal, search the project's first transcript:

```sh
veecut transcript-search "the words to remove" -p SLUG --json
veecut cut-phrase "the words to remove" -p SLUG
```

Search matches whole spoken words, ignoring case and punctuation, and lists the nearest words when nobody says exactly that. A clip made from a long recording plays only a part of it: `--source` searches all of the recording, and `veecut transcript --source` prints it. It reports source and timeline start and end times to millisecond precision; `veecut transcript` also reports sentence ranges. If the wording occurs more than once, choose the 1-based `--occurrence N`. Without it, an ambiguous cut refuses to change the project. Cuts use the transcript's word timings and can be undone with `veecut undo`.

If the edit has no transcript yet, press **Add captions** first, or run `veecut captions --rebuild`.

## Choose a project

CLI `-p` and MCP `project` accept a slug, project folder or `project.json` path. The name alone (`-p my-edit` for `my-edit-2026-12-11`) works when only one project carries it. When nothing is called that, VeeCut names the projects that fit, or those there are; `veecut status` lists them too. Without `-p`, VeeCut uses the most recently changed project.

`veecut status` leaves out the words of the captions, so that an agent can read it for a long video. `--captions` adds them.

CLI `-p` works before or after the subcommand, and an existing project path can find its workspace from outside it. An explicit `--workspace` takes precedence, and MCP stays in its server workspace. Paths cannot escape the selected workspace. MCP exposes `transcript_search` and `cut_phrase` with `phrase`, plus optional `occurrence` for the cut. With `voices` and `say` an agent adds a voice-over; a voice that still needs a download makes it ask you first. The [command line reference](architecture.md#command-line-veecut) lists every command and MCP tool.
