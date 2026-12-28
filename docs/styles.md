# Styles and skills

A style changes how an edit looks and sounds: captions, colours, text, transitions, music. Applying one changes the project in one undo step.

Styles and skills are presets you choose, never defaults. Until you pick one, Claude, Codex and OpenCode are not given it when VeeCut starts them ([what an agent gets](agents.md#what-an-agent-gets-and-may-do)).

A skill is a folder with a `SKILL.md` that tells agents how to edit. A skill that also has a `veecut.toml` look pack appears in Studio as a style. VeeCut draws every style with its own renderer and never runs the scripts inside a skill.

## Try and apply a style

Open **Looks > Styles** in Studio. **For this video** shows styles suited to your edit and the looks you saved. **Looks > Mine** shows only your own.

- **Try** previews a style. **Apply**, or dragging its thumbnail onto the picture, commits it.
- **Info** lists the parts a card changes and lets you copy its name for an agent.
- Press Cmd+F (Ctrl+F on Windows) to search by name or part. Use Up and Down to pick a result, Enter to preview it and Esc to clear the search. Previewing leaves the edit alone.

Studio reads your styles again after an agent run, even if it stopped or failed, and each time you open **Settings > Styles**. For a change made in another app while that window is open, press **Look again**. If a style changes during a preview or while you fill in its inputs, review the updated style before applying it. Reading them again never applies a style.

## Use one part of a style

Open **Use only** on a card. Each row is one part the style offers, such as Captions, Music or Transitions. Click the name to apply it immediately. To preview it first, click **Try** on its row or drag the name onto the picture. Play the video to hear music or sounds. Choose **Apply** to keep the change in one undo step or **Cancel** to keep the original. Music, sounds and layers replace only that part's generated items. Other parts and the base style stay as they were.

To compare the same part across styles, press **What it changes** in **Looks > Styles** and pick a part. For example, **Captions only** shows every style and saved look with caption settings. Use **Try**, Enter in search, or drag a thumbnail onto the picture to preview just the captions. **Apply** changes only that part. For Music or Sounds, choose **Try** then **Play** to listen. Click the **×** beside the part name to return to your previous category.

Studio's names for the parts and their ids in files and on the command line: Background `canvas`, Color `look`, Captions `captions`, Text `text`, Clips `clips`, Transitions `transitions`, Layers `overlays`, Music `music`, Sounds `sfx`.

The menu **What it changes** shows the last pack used for each part. **Check again** compares the installed files to the saved versions. If a pack changed or went missing, the check leaves the edit alone, and you can still adjust the timeline by hand. `veecut status --json` and MCP `status` report the same information under `style_parts`.

## Save your own style

Press **Save this style**: the card with the plus in **Settings > Styles**, or in the menu of **Looks > Styles**. Give it a name, with spaces if you like. The parts this edit changed are ticked; tick what to keep and press **Save**. **More** has a line for when agents should use it. The style is saved in this workspace, in a folder made from its name: `evening-news` for "Evening news".

Find it in **Looks > Mine**. Try the card on another edit or drag it onto the picture. Applying it leaves the other parts and base style alone.

Music and sounds use verified built-in kit rules, not personal files or manual volume changes. Layers keep their fixed words and are never ticked for you. A part that cannot be saved is dimmed, and its hint says why. No recordings, transcripts or font files are bundled. Older editors without `parts_only` cannot apply these looks.

## Share a project with an older editor

Recording where each style part came from saves project format 4. For the v0.2.0 pre-release, right-click the project on the first screen and choose **Copy for older editors**, or run `veecut copy --for-v3 -p SLUG`. The separate copy keeps the edit, including the base look and all styled items, but omits the history of each part. The original keeps everything. Opening a project or trying a style does not upgrade it.

**Check the copy in the receiving editor before exporting.** The v0.2.0 pre-release can show later words too early in Reveal captions on bright footage. Export from the newer build if you need its rendering fixes.

## Built-in styles

`veecut init` installs four looks:

- `veecut-arcade`: pixel blocks on pictures, a pixelate transition on every cut, an HP meter across the whole video, Press Start 2P captions and a chiptune bed, with a coin on each text entrance and a blip on each cut. It also sets the canvas to 9:16.
- `veecut-editorial`: soft black-and-white pictures on a paper background, Inter reveal captions, a coral `#D97757` accent and marker highlight, a whip on every second cut and a soft sub thump on cuts.
- `veecut-skylight`: 9:16 podcast clips after the free Skylight skill by Final Phase. Lowercase DM Sans captions about 65% down with a pale `#CFE0F5` keyword and no box, a `#2A5CFF` marker band, a 0.17 s focus-in on every cut and a slow push on B-roll. No sounds or music. Use it with `--kind clips` or `--kind podcast`: `veecut edit inbox/podcast.mp4 --kind clips --clips 2 --skill veecut-skylight`.
- `veecut-graphite`: a 9:16 talking-head look adapted from Final Phase's Graphite. White phrase captions and red script accents give way to grey graph-paper cards timed to marked words. It leaves the camera and music alone.

The built-in styles' clip grades and camera motion change pictures and B-roll, not your own camera. `veecut init` rewrites the built-in looks, so save changes under a new name.

## More styles from VeeCut

These install separately from [the `looks/` catalog](../looks/index.json):

- `veecut skills add veecut:eyeshine`: a moonlit, faceless horror look.
- `veecut skills add veecut:gallery`: a 9:16 or 16:9 talking-head style with paper cutaways, spoken-word cues and a blue quote card.
- `veecut skills add veecut:archive-cutout`: speech-timed paper cutouts. It needs your pictures:

```sh
veecut skills add veecut:archive-cutout
veecut skills check archive-cutout
veecut skills apply archive-cutout -p SLUG --set 'accent=#D22836' \
  --slot pictures=asset-3,asset-4 --dry-run
```

Replace the example asset IDs with image IDs from `veecut status --json`. Remove `--dry-run` to apply.

## Add any skill

You can add a video skill from a folder, a `.zip` or `.tar.gz`, GitHub, a Google Drive file or public folder link, or an https link.

In Studio, open **Settings > Styles** and drop a folder or archive on the window. Or press **Find more**, then paste a link and press Enter, or choose a file with the folder icon. A new style is chosen when it is there. A skill without a look goes to your agent, and **Show it** opens it in Connections.

- **Yours** shows your styles on your own edit. Choose one to see what it is for, and press **Apply** to use it. **Settings > Connections** ends with the skills only your agent uses. Its menu opens the folder, checks it, brings the newest version and removes it. **Details** has the licence, where it is from and its scripts. A warning sign means it has no licence, cannot be read or needs a newer VeeCut.
- **Find more** starts with what is good for this video, then the whole [catalog](#skills-catalog). A skill that is not marked safe, or that no list knows, is added only after you press **Add anyway**.

On the command line:

```sh
veecut skills add ~/Downloads/a-skill.zip        # or a folder, .tar.gz, GitHub owner/repo, Google Drive file or folder, or https link
veecut skills list --installed                   # mixes and their parts, full styles, agent skills and licence notes
veecut skills list --installed --only music      # styles and mixes with a music bed
veecut skills list --installed --mixes --query "news"    # saved mixes matching the name or description
veecut skills check NAME                         # id, digest, the parts it styles, slots, engine requirements, files and fonts
veecut skills apply NAME -p SLUG                 # restyle a project; veecut undo takes it back (--only SECTION for one declared part)
veecut edit --skill NAME                         # run the recipe, then apply the look before the draft renders
veecut skills new my-look --from-project -p SLUG # save this project's look as your own skill
veecut skills new my-mix --from-project --only captions,music -p SLUG
veecut skills remove NAME
```

Installing, adding, updating and removing skills are yours to do: these commands refuse when an agent that VeeCut started runs them, and no MCP tool does it.

VeeCut copies and inspects an added skill but never runs the scripts inside it. `skills add` and `skills check` list any scripts and licence files they find, and warn "No licence file: personal use only; do not redistribute" when there is none. Agents are told not to run them either: the workspace `AGENTS.md` and the core skill forbid running skill scripts or installing their tools, and the installed `SKILL.md` of a skill with scripts (added or from the catalog) starts with a VeeCut note saying so.

A public Google Drive folder link works when the folder holds exactly one `.zip` or `.tar.gz`; VeeCut picks that archive and ignores the other files. Downloads use HTTPS only and stop at a size limit when they unpack.

Use `--set KEY=VALUE` to override a style variable and `--slot NAME=VALUE1,VALUE2` to fill an input slot. Repeat the flags for more inputs. For image slots, use project asset IDs, absolute paths, or paths relative to the project folder.

Schema 2 styles can take inputs such as pictures or an accent colour and place keyed layers and sounds at events such as spoken words, cuts or beats. Older schema 1 styles still load. Run `veecut skills apply NAME --dry-run` to see when each trigger fires before changing the project.

To turn someone else's skill into a look pack, point your agent at [`reference/skills.md`](../crates/veecut-engine/skill/reference/skills.md); each workspace has a copy in `.agents/skills/veecut/reference/`.

## Add-on skills from creators

Creators share free video skills as Drive folders. These two were tested with VeeCut on 2026-11-24; add them with `veecut skills add <link>`. Each keeps its own licence and credit.

| Skill | By | Licence | What VeeCut does with it |
| --- | --- | --- | --- |
| [Skylight](https://drive.google.com/drive/folders/1eoeFQKOTJ8IDDCpgtKWhz9ExG622jLaZ): a long podcast into a premium 9:16 clip | Final Phase | MIT | Its own pipeline (Node, Python, HyperFrames) is not run. The built-in `veecut-skylight` look recreates its caption, colour and cut style natively; the add-on's `SKILL.md` stays available to agents as reference. A free model (Hy4 flash Free) made a 22.6 s Skylight-style clip from a 17-minute NASA podcast in about 6 minutes. |
| [Drama Autopilot](https://drive.google.com/drive/folders/1FOPljXnhjRbP9KLHIsB_Jg9dR2u1TPMV): a whole AI short-drama series | Not named in the pack | None: personal use only | An agent-only skill built on Higgsfield's `/short-drama` flow, which exists only in [Higgsfield's MCP connector](https://higgsfield.ai/mcp), not in its CLI or in VeeCut's Higgsfield tools. Run it in an agent connected to that MCP server, then import the finished episodes as ordinary media to edit them in VeeCut. |

VeeCut's built-in looks contain none of these packs' code, art, sounds or fonts. See [CREDITS.md](../CREDITS.md#creator-add-on-skills).

## Skills catalog

VeeCut keeps a list of community video skills by kind of video, from [awesome-claude-video-skills](https://github.com/zhuyansen/awesome-claude-video-skills). The list refreshes itself every 24 hours. **Update the list** in **Settings > Styles > Find more** or `veecut skills sync` refreshes it by hand.

`veecut skills recommend --kind K` shows the best catalog skills for a kind of video: SAFE ones, tested first, then by stars. `veecut skills search Q`, `show REPO`, `install REPO`, `update [REPO]` and `remove REPO` do the rest.

VeeCut never runs anything from a skill repository: it downloads the repository at a pinned commit, copies the folders that hold a `SKILL.md` into the workspace and records the commit in `skills.lock.json`. Each skill keeps its own licence. Many catalog skills need Node, Chrome, Remotion or HyperFrames; read a skill's README before you use it.

Installed skills do not update by themselves. After its daily sync VeeCut names the ones that have a newer version, and `veecut skills update` installs them. A skill's instructions steer every later agent run, so read what changed.

The catalog settings live in `~/.veecut/config.toml` (or under `VEECUT_HOME`):

```toml
[skills]
auto_sync_hours = 24   # 0 turns automatic syncing off
auto_update = false    # true installs new versions of SAFE skills after a sync
safe_only = true       # refuse skills not graded SAFE unless you pass --force
```
