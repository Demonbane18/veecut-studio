# Coding agents in a VeeCut workspace

Two things are separate. **Connecting** an agent lets Studio and `veecut agent` start it: nothing is connected until you choose it in Studio's Connections window or run `veecut connect NAME`, and `veecut disconnect NAME` takes it back. **The files below** let an agent you start yourself find VeeCut in this folder. To use VeeCut from that agent in any folder, open the menu of its card in Connections and choose **Use in any folder**. It shows the entry first and adds it with the agent's own command.

`veecut init` installs workspace instructions, the built-in skills and the MCP configuration listed below. Run it again after upgrading VeeCut. `veecut connect` reports agent readiness and the state of these files; `--json` includes the same file checks under `wiring`. Outside a workspace, `connect` still reports agents and sets `wiring` to `null`.

Whatever the harness allows by itself, VeeCut's MCP tools use only files inside the workspace, links included. Media, subtitles and texts from elsewhere are refused, and the person puts them in `inbox/`. [What an agent may do](agents.md#what-an-agent-gets-and-may-do) has the whole list.

A current file means its VeeCut entry matches this build. It does not mean the harness has approved the server, trusted the folder or signed in. These checks read files; they do not start agents or approve anything.

## Harness matrix

The launch column describes the drivers in [the engine](../crates/veecut-engine/src/agent/mod.rs), used by both Studio and `veecut agent`. A "Yes" there does not claim a signed-in session was exercised during this check, except where the verified column says so. Skill paths below come from the linked primary sources; skill activation was not tested. Verification date: 2026-12-11.

| Harness | Runs from Studio and `veecut agent` today | Finds workspace MCP | Finds the VeeCut skill | What was verified, how and version | What you do yourself |
| --- | --- | --- | --- | --- | --- |
| Claude Code | Yes | `.mcp.json`, `mcpServers.veecut` | [`.claude/skills/veecut/`](https://code.claude.com/docs/en/skills.md) | 2.1.305: `claude mcp list` listed `veecut` as pending approval. | Open Claude, review workspace trust and approve the project server. Sign in if needed. [MCP approval](https://code.claude.com/docs/en/mcp.md). |
| Codex | Yes | `.codex/config.toml`, `[mcp_servers.veecut]`, after project trust | [`.agents/skills/veecut/`](https://learn.chatgpt.com/docs/build-skills.md) | 0.154.0: `codex mcp list` omitted the untrusted project server, then listed it as enabled after the test home marked this folder trusted. On 2026-12-13 a signed-in `veecut agent --with codex --effort low "Make the captions a bit bigger."` on a copy of the sample took 28 s, raised the caption size from 0.045 to 0.05 with `veecut ops`, and `veecut undo` restored the project. On 2026-12-23, with its shell read-only and unused features off, two changes in one note took 56 s and 185k tokens; `veecut undo` restored both. | Trust the folder yourself and sign in if needed. VeeCut never writes a trust decision. [Project MCP configuration](https://learn.chatgpt.com/docs/extend/mcp.md). |
| Antigravity | Yes | Not verified. The documented `.agents/mcp_config.json` candidate was not discovered by the installed CLI; VeeCut does not write it. | [`.agents/skills/veecut/`](https://antigravity.google/docs/customization-discovery.md) | 1.5.28: `agy mcp list` printed `No MCP servers configured.` with the documented candidate present. Adding `.mcp.json` did not change that result. On 2026-12-13, 1.5.30 on its free plan, started by `veecut agent --with antigravity` (stream-json, allowed to run `veecut` commands for that run), made the same caption request in 27 s: 0.045 to 0.055 with `veecut ops`, then a check frame, and `veecut undo` restored the project. | Configure VeeCut with the CLI's own MCP settings and sign in if needed. Check its output; do not assume the documented workspace file works on this version. [MCP documentation](https://antigravity.google/docs/mcp/). |
| OpenCode | Yes, 1.x and 2.x over ACP (`opencode acp`), with VeeCut's MCP server given in `session/new` | `opencode.json`, `mcp.veecut` | [`.agents/skills/veecut/` or `.claude/skills/veecut/`](https://opencode.ai/docs/skills.md) | 1.18.23: `opencode mcp list` connected to `veecut`. It rejected the newer `mcp.servers.veecut` shape. On 2026-12-13 its free default model made the same caption request in 23 s (0.045 to 0.052, one `veecut ops` change), and `veecut undo` restored the project. On 2026-12-23, 1.19.4 and 2.6.7 with a local test model each made one caption edit through VeeCut's MCP tools, and `veecut undo` restored it. A program planted in the workspace's `opencode.json` did not run. | Nothing for a free model. Otherwise configure your model/provider. The listing needed no trust or sign-in prompt. [MCP configuration](https://opencode.ai/docs/mcp-servers.md). |
| Hermes Agent | Yes, over ACP (`hermes acp`), with VeeCut's MCP server given in `session/new` | No project file is documented. For any folder: `hermes mcp add veecut --command <veecut> --args mcp --workspace <folder>`. | `.agents/skills/` only inside a git checkout, after `hermes skills trust`, per its [documentation](https://hermes-agent.nousresearch.com/docs/user-guide/features/skills); not tested. | 1.0.8 on 2026-12-23, with a local test model: one caption edit through VeeCut's MCP tools in 23 s, and `veecut undo` restored it. | Install it with its ACP extra (`hermes acp --check` says whether it is there) and pick a provider with `hermes model`. Its own settings decide which other tools it may use. |
| oh-my-pi | Yes, over ACP (`omp acp`), with VeeCut's MCP server given in `session/new` | `.mcp.json` or `opencode.json`, per its documentation, not verified here. No `.omp/mcp.json` is generated. | [`.agents/skills/veecut/` or `.claude/skills/veecut/`](https://raw.githubusercontent.com/can1357/oh-my-pi/main/docs/skills.md); a real run read `.claude/skills/veecut/SKILL.md`. | 18.8.3: one signed-in `veecut agent --with omp` edit made the requested one-line change through VeeCut's MCP tools, and `veecut undo` restored the file byte for byte (see below). `omp --help` has no MCP listing subcommand. | Install and sign in yourself (`omp login`). omp's own settings decide which tools run without asking. [ACP](https://agentclientprotocol.com/protocol/v1/overview.md). |
| pi | No | `.pi/mcp.json`, `mcpServers.veecut`. Unverified locally; emitted from the [primary MCP documentation](https://pi.dev/docs/latest/mcp). | [`.agents/skills/veecut/`](https://pi.dev/docs/latest/skills), after project trust; unverified locally. | Not installed. No runtime verification or version. | Install and sign in yourself, then review and trust the folder. Project MCP and project skills are skipped without trust. [Security documentation](https://pi.dev/docs/latest/security). |
| Gemini CLI | Yes | `.gemini/settings.json`, `mcpServers.veecut` | [`.agents/skills/veecut/`](https://geminicli.com/docs/cli/skills.md) | 0.46.0: `gemini mcp list` found `veecut` but disabled it because the folder was untrusted. | Trust the folder yourself and sign in if needed. No trust setting is written by VeeCut. A run VeeCut starts trusts the folder for that run only, and only when `.gemini/` and `.env` hold nothing but what VeeCut writes; with your own settings there, run `gemini` in the folder once and answer its trust question. [Trusted folders](https://geminicli.com/docs/cli/trusted-folders.md). |
| Grok Build | Yes, over ACP (`grok agent stdio`), with VeeCut's MCP server given in `session/new` | `.grok/config.toml`, `[mcp_servers.veecut]` | Claude skill compatibility is documented, but the [page](https://docs.grok.com/build/features/skills-plugins-marketplaces.md) does not specify its Claude folder paths. Discovery of VeeCut's `.claude/skills/veecut/` remains unverified. | 1.0.77 (50ca579fa996): `grok mcp list` listed `veecut mcp (project)`. 2.0.31 on 2026-12-30, with a local test model: one caption edit through VeeCut's MCP tools. It could not run a command, search, or read `.env`, and settings planted in the workspace's `.grok` and `.claude` allowed nothing. No account was used. | Sign in if needed and review any prompts when opening the harness. No trust prompt occurred during listing. [MCP configuration](https://docs.grok.com/build/features/mcp-servers.md). |
| T3 Code | No | Through the agent it starts, from that agent's own workspace file (for example `.mcp.json` for Claude Code, `.codex/config.toml` for Codex). The manual settings entry below adds VeeCut for every agent T3 runs. | Its wrapped agent discovers skills; no separate T3 skill folder is documented. [Tools](https://t3.codes/docs/tools.md). | Not installed. Both paths come from T3's documentation and are unverified locally. | Install T3, start the agent in the VeeCut workspace and approve or trust as that agent asks, or add the entry. Configure or sign in to the chosen provider. |
| Qwen Code | Yes, over ACP (`qwen --acp`), with VeeCut's MCP server given in `session/new` | `.mcp.json`, shared with Claude Code | [`.agents/skills/veecut/`](https://raw.githubusercontent.com/QwenLM/qwen-code/main/docs/users/features/skills.md) | 0.21.4: `qwen mcp list` listed `veecut` as pending approval after `.mcp.json` was added. On 2026-12-30, with a local test model: one caption edit through VeeCut's MCP tools, without a shell or a search. Settings planted in the workspace's `.qwen` could allow a command, so VeeCut does not start it there. No account was used. | Review and approve the project server and sign in if needed. [Project MCP configuration](https://raw.githubusercontent.com/QwenLM/qwen-code/main/docs/users/features/mcp.md). |
| Any ACP agent | Yes, as `--with acp` once `[agent] acp = [...]` names its command | VeeCut's MCP server is given in `session/new`. | The agent's own rules. | Handshakes in empty test homes, no prompt sent: OpenCode 1.18.23 (`opencode acp`) opened a session; Grok 1.0.77 (`grok agent stdio`), Gemini CLI 0.46.0 (`gemini --acp`) and Antigravity 1.5.28 (`agy acp`) answered `session/new` with -32000, authentication required. | Name the command, sign in with that agent's own tool. |

No Cursor or T3 configuration file is created. Antigravity's documented file and OMP's native file are omitted because this check did not confirm their discovery. OpenCode's old shape is intentional: [its migration guide](https://opencode.ai/docs/migrate-v1.md) says V2 still accepts it, while V1 must not read V2-only configuration.

## Which bytes VeeCut owns

The configuration table lives in [workspace/harness.rs](../crates/veecut-engine/src/workspace/harness.rs). These are the only configuration files it writes:

| File | VeeCut-owned part | Content |
| --- | --- | --- |
| `AGENTS.md` | `<!-- veecut:start -->` through `<!-- veecut:end -->` | Workspace editing and safety instructions. |
| `CLAUDE.md` | The same Markdown markers | `@AGENTS.md`. [Claude imports](https://code.claude.com/docs/en/memory.md). |
| `GEMINI.md` | The same Markdown markers | `@./AGENTS.md`. [Gemini imports](https://geminicli.com/docs/cli/gemini-md.md). |
| `.mcp.json` | `mcpServers.veecut` | `{"command":"veecut","args":["mcp"]}`. |
| `.codex/config.toml` | `# veecut:start` through `# veecut:end` | `[mcp_servers.veecut]`, `command = "veecut"`, `args = ["mcp"]`. |
| `.gemini/settings.json` | `mcpServers.veecut` | The same stdio command. |
| `opencode.json` | `mcp.veecut` | `{"type":"local","command":["veecut","mcp"],"enabled":true}`. |
| `.grok/config.toml` | `# veecut:start` through `# veecut:end` | `[mcp_servers.veecut]`, `command = "veecut"`, `args = ["mcp"]`. |
| `.pi/mcp.json` | `mcpServers.veecut` | The same stdio command. Discovery unverified locally. |

Other text and keys belong to you. Init preserves their bytes, including whitespace and JSON escape/number spelling. It inserts a missing key without reserializing the rest of the JSON. Existing imports outside a managed block remain untouched. A changed `veecut` MCP entry is reported as customised and kept, including an OpenCode entry already written in its native V2 shape. To let VeeCut manage it again, remove only that entry and run `veecut init`.

JSON or TOML that VeeCut cannot parse, and incomplete or repeated block markers, are reported with their file paths and left unchanged. This includes JSONC comments even when the harness itself accepts them. An existing empty JSON file is invalid, not a missing file. Files that cannot be read fail init instead of being overwritten. Keep a deliberately custom format, or repair the reported file and run `veecut init`. Configuration writes use `fsutil::write_atomic`.

Built-in skills are different: the embedded `veecut`, `veecut-arcade`, `veecut-editorial`, `veecut-skylight` and `veecut-graphite` folders in `.agents/skills/` and `.claude/skills/` belong to VeeCut. Init replaces their whole contents and removes stale files. Keep your own skills under other names. Those regenerated files use ordinary writes, as before.

## Higgsfield generation tools

Every harness connected to `veecut mcp` receives these tools through `tools/list`; no extra
server or token is needed. The user installs the official Higgsfield CLI and connects through
Studio's Media > Generate or `veecut connect higgsfield`. VeeCut never reads the CLI's credentials.
The built-in `reference/higgsfield.md` is embedded in both workspace skill copies by `veecut init`.

| Tool | Inputs and result |
| --- | --- |
| `higgsfield_status` | No arguments. Returns tagged readiness: `ready` with `plan` and `credits`, or `not_installed`, `signed_out`, `no_workspace`, `check_failed`; `agents_may_spend` says whether `generate` may create paid jobs. No account identity or tokens. |
| `generate_models` | Required `media`: `image`, `video`, `song` or `sound`. Returns `models` with `id` and `name`. Optional `model` also returns its `params` schema. |
| `generate_quote` | Required `media`, `prompt`; optional `model`, `params`, `start_image`, `project`. Returns `credits`, resolved `model`/`params`, `media`, `project`, `start_image` and `start_image_uploaded`. Creates no job. |
| `generate` | Same job inputs, plus required accepted `credits`; optional `add_to_project`, `at`, `wait_seconds`. Refuses unless the human set `agents_may_spend = true`. Checks a fresh quote and limits before creation. Returns `status: done` with `path`, `job_id`, `credits`, `media`, `ai_generated`, `asset`, `project`, `at`; or `status: running` with `job_id`, `project`, `add_to_project`, `at`. |
| `generate_wait` | Required `job_id`; optional `project`, `add_to_project`, `at`, `wait_seconds`. Resumes a job recorded in this workspace; no new job or charge. Same done/running result as `generate`. |

Tell the human the quote and get approval before calling `generate`. A start image is uploaded
to Higgsfield even for `generate_quote`: explain which file will be sent and get permission first.
MCP verifies the opened file's location inside the workspace and accepts only a sniffed picture
or video. It holds a private snapshot until the request finishes, so a replaced path cannot
redirect an upload during model or price lookups.
Absolute paths and workspace-relative paths work; paths outside the workspace, symlink escapes
and documents do not. `params` takes scalar model values as strings; media flags, reference
lists, upload inputs and `@file` values are refused. Use `start_image` as the only upload input.

With no `model`, images use `gpt_image_2_6`; video uses `seedance_2_5` with draft enabled,
5 seconds and 720p. Project shape supplies the aspect ratio. Prefer a sub-credit picture
with VeeCut's Rust motion when that can replace a 15+ credit video, and always quote current prices.
No project is needed to generate media. When projects exist, omission of `project` uses the current
project for shape; explicit selectors stay inside this server's workspace.

`add_to_project=true` imports the finished result into the project's Files. Optional `at`
also places it: a picture or video on B-roll, a sound on its own track, a song under the whole edit.
It requires `add_to_project=true` and finite, non-negative seconds.
Without `at`, import does not change the timeline. Imports save through the same guarded ops
and undo path as other MCP media tools. Generated files keep their AI provenance and sidecar.

`voices` also names the voices of a connected Higgsfield account. `say` and `edit` stop with the price
of such a voice and go on only with that number as `credits`, where agents may spend.

The CLI also supports `edit --generate-pictures [--picture-style TEXT]` for explainer, promo,
music-video and documentary. It quotes the missing-line batch before creating jobs and asks
for terminal confirmation; `--yes` accepts that total. These consent flags are not MCP `edit`
inputs. Through MCP, quote each required picture with `generate_quote`, tell the person the
combined price, then, if agents may spend, call `generate` with their accepted credits.
Generation failures must keep the recipe's fallback and be named in review, not replaced by
another paid attempt.

`wait_seconds` must be an integer from 1 to 600, default 120. Out-of-range or fractional values
are errors, not clamped waits. A timeout returns `running`; the server job is still active.
Placement must be below 86400 seconds, and the known clip duration must fit before that limit.
An uncertain interrupted creation stays blocked until automatic reconciliation finds one match
or the human chooses a result with `veecut generate jobs --reconcile`.
Resume with `generate_wait`, repeating `add_to_project` and `at` if requested. When importing,
`project` defaults to the job's recorded project, or the current one if none was recorded.
Do not start another generation because a wait timed out.

Default limits are 40 credits per job and 200 credits over a rolling 24 hours across workspaces,
set by `[higgsfield]` in `~/.veecut/config.toml`. Agents spend nothing until `agents_may_spend = true`
is set there; `veecut generate` and `edit --generate-pictures` follow it too when an agent VeeCut
started runs them. Only the human changes these settings or accepts a changed price. Agents
never sign in, sign out, switch billing workspaces or handle tokens. Label generated media as
AI-generated and disclose realistic AI content when publishing.

The harness discovery checks below predate these tools; they do not establish real generation
or upload verification.

## Verification notes

**Live edits, 2026-12-30 (macOS, throwaway workspace):** OpenCode 1.19.4 with `opencode/glm-5.3-flash-free` saved, which OpenCode no longer offers, went on with Hy4.1 flash Free and made the captions bigger (0.045 to 0.056) in 86 s, for free. OpenCode with a DeepSeek key, Grok Build 2.0.31 and Qwen Code 0.21.4 each made one caption edit against a local test model that asks for one fixed `ops` call. That tests the connection, not a model's judgement or a real account.

**Live edits, 2026-12-23 (macOS, throwaway workspaces, `--no-fallback`):** Codex on the owner's account made both changes of "Make the captions a bit bigger and remove the opening title." as one undo step. OpenCode 1.19.4, OpenCode 2.6.7 and Hermes 1.0.8 ran against a local test model that asks for one fixed `ops` call, which tests the connection and not a model's judgement. Claude Code and Antigravity were signed out, so only their commands were checked.

**Live edits, 2026-12-11 (`veecut -p PROJECT agent --with NAME --no-fallback "set the caption size to …"` on macOS, the owner's signed-in accounts, a throwaway workspace):** OpenCode (free model, 16 s), Antigravity (free plan quota, 25 s) and oh-my-pi over ACP (29 s, it reported $2.25) each changed `captions.size` in the named project with one `veecut ops` call and nothing else. Gemini CLI 0.46.0 is signed out on this Mac; its run now ends with "Gemini CLI is not signed in … Run `veecut connect gemini --login`". Codex is signed in but out of its weekly allowance, and Claude Code is signed out, so neither made a live edit in this pass.

The checks ran twice on 2026-12-11, on macOS. First, each CLI's reader was tested with configuration files added by hand to a throwaway workspace made by the released `veecut 0.1.0 (e28472a)`, which wrote only `opencode.json`. The output quoted below is from that run. Second, a workspace made by `veecut init` from the build that contains this wiring was listed the same way, with no file touched by hand: Claude Code and Qwen Code listed `veecut` as pending approval, Gemini CLI listed it as disabled until the folder is trusted, Grok listed it as a project server, OpenCode connected to it, and Codex listed it as enabled once the test home marked the folder trusted.

Listings used an initially empty home folder, not a real account or its configuration. Codex additionally used `CODEX_HOME` under that home; OpenCode used isolated `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME`; OMP used isolated `PI_CODING_AGENT_DIR`. No prompt was sent, no agent session started, no sign-in performed and no interactive trust or approval prompt accepted. Versions came from each CLI's `--version`; command discovery came from `--help` and MCP subcommand help.

Before candidate files were added, only OpenCode saw `veecut`. Claude, Gemini, Antigravity, Grok and Qwen reported no servers. Codex's first listing failed because the explicitly selected test `CODEX_HOME` did not yet exist; after creating it, the untrusted project listing reported no servers.

The candidate-listing output is quoted here. Whitespace inside these blocks is the CLI's output; no server status has been inferred from a successful exit code.

Claude Code, `HOME=/tmp/veecut-probe2/HarnessWiring/home claude mcp list`:

```text
Checking MCP server health…

veecut: veecut mcp - ⏸ Pending approval (run `claude` to approve)
```

Gemini CLI, `HOME=/tmp/veecut-probe2/HarnessWiring/home gemini mcp list`:

```text
Warning: MCP servers are configured but disabled because this folder is untrusted.
User-level servers are also suppressed in untrusted folders to prevent accidental side-effects.

Configured MCP servers:

○ veecut: veecut mcp (stdio) - Disabled
```

Grok, `HOME=/tmp/veecut-probe2/HarnessWiring/home grok mcp list`, before adding `.mcp.json` so only Grok's native file could supply the server:

```text
  veecut: veecut mcp (project)
```

OpenCode, `HOME=/tmp/veecut-probe2/HarnessWiring/home XDG_CONFIG_HOME=/tmp/veecut-probe2/HarnessWiring/home/.config XDG_DATA_HOME=/tmp/veecut-probe2/HarnessWiring/home/.local/share XDG_CACHE_HOME=/tmp/veecut-probe2/HarnessWiring/home/.cache opencode mcp list`, with `mcp.veecut`:

```text

┌  MCP Servers
│
●  ✓ veecut connected
│      veecut mcp
│
└  1 server(s)

```

The same command with only `mcp.servers.veecut` exited 1:

```text
Error: Configuration is invalid at /private/tmp/veecut-probe2/HarnessWiring/workspace/opencode.json
↳ Expected { readonly "type": "local", ... } | { readonly "type": "remote", ... }, got {"veecut":{"command":["veecut","mcp"],"disabled":false,"type":"local"}} mcp.servers
↳ Missing key mcp.servers.enabled
```

Antigravity, `HOME=/tmp/veecut-probe2/HarnessWiring/home agy mcp list`, with `.agents/mcp_config.json`, and again after adding `.mcp.json`:

```text
No MCP servers configured.
```

OMP, `HOME=/tmp/veecut-probe2/HarnessWiring/home PI_CODING_AGENT_DIR=/tmp/veecut-probe2/HarnessWiring/home/.omp/agent omp config get mcp --json`, exited 1. `omp --help` had no MCP listing command; this was a settings lookup, not a server list:

```text
Unknown setting: mcp

Run 'omp config list' to see available keys
```

Qwen Code, `HOME=/tmp/veecut-probe2/HarnessWiring/home qwen mcp list`, after adding `.mcp.json`:

```text
Configured MCP servers:
● veecut: veecut mcp (stdio) - Pending approval
```

Codex, `HOME=/tmp/veecut-probe2/HarnessWiring/home CODEX_HOME=/tmp/veecut-probe2/HarnessWiring/home/.codex codex mcp list`, with a project `.codex/config.toml` but no saved project trust:

```text
No MCP servers configured yet. Try `codex mcp add my-tool -- my-command`.
```

For the second Codex listing only, the test home was given this documented [project trust setting](https://learn.chatgpt.com/docs/config-file/config-reference.md). `pwd -P` supplied the canonical path. This touched only the synthetic home, not the owner's Codex configuration, and did not answer an interactive prompt:

```toml
[projects."/private/tmp/veecut-probe2/HarnessWiring/workspace"]
trust_level = "trusted"
```

The same listing command then printed:

```text
Name    Command  Args  Env  Cwd  Status   Auth       
veecut  veecut   mcp   -    -    enabled  Unsupported
```

`Unsupported` is the CLI's Auth column, not a failure to discover the stdio server. This check verified trusted-project file discovery, not a tool call. In real use, the person decides whether to trust the folder.

`which pi t3` printed nothing and exited 1. Neither harness was available for a listing.

### oh-my-pi over ACP

This was a real run with the owner's signed-in omp 18.8.3, in a throwaway workspace made with `veecut init`, `veecut sample` and `veecut edit --no-render --name acp inbox/veecut-sample.mp4`. The command, from the workspace:

```sh
veecut agent --with omp --no-fallback "In project acp-2026-12-11, make the captions bigger by multiplying captions.size by exactly 1.25. Use one veecut ops set operation on /captions/size. Keep every other project field unchanged. Do not render or open a video. Reply with the previous and new caption sizes."
```

It exited 0 after 4 min 31 s on omp's default model (reported cost $4.33). The only change to `project.json` was `captions.size` from 0.045 to 0.05625, made by one `veecut ops` call through omp's MCP device `xd://mcp__veecut_ops`; `veecut undo` then left the file identical to the copy taken before the run. omp sent no permission request in this run: it asks only for `bash`, `edit`, `delete` and `move`. A second run with `--model anthropic/claude-haiku-5-5` made the same change in 17 s for a reported $0.008. The transcript fixtures in `crates/veecut-engine/src/agent/protocol/testdata/` hold the handshakes of each CLI listed above.

## T3 Code manual entry (unverified locally)

Merge this one entry into `mcpServers` in `<t3-home>/userdata/settings.json` (default `~/.t3/userdata/settings.json`). Do not replace your other settings or servers:

```json
{
  "mcpServers": {
    "veecut": {
      "command": "veecut",
      "args": ["mcp"]
    }
  }
}
```

The path and shape come from [T3's tools documentation](https://t3.codes/docs/tools.md) and its [settings decoder](https://raw.githubusercontent.com/pingdotgg/t3code/main/apps/server/src/serverSettings.ts). T3 adds these servers to supported wrapped agents when sessions start. The documentation says its Pi and Muse Code providers do not receive these MCP settings yet. Start the chosen agent in the VeeCut workspace; the example does not add a `cwd` field, which T3's stdio settings decoder does not expose.

You may not need the entry. According to [T3's tools page](https://raw.githubusercontent.com/pingdotgg/t3code/main/docs/user/tools.md) (read 2026-12-13), T3's servers come on top of the ones each agent loads from its own configuration, and T3 never edits those files. A Claude Code or Codex session that T3 starts in the workspace still loads VeeCut from the files `veecut init` writes, once you approve or trust them in that agent. Settings → Tools → **Found in your agents** lists those servers, and **Add** copies one into T3's own list so every agent gets it.
