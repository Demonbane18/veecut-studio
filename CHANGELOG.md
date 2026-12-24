# Changelog

What changed in VeeCut Studio, newest first, in the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## Unreleased

### Added

- Change a clip's speed and its length follows: `set_speed` in `veecut ops` and over MCP keeps the part of the video you chose, moves everything after it, and keeps captions, text and sounds on the picture they belong to.
- Crop a clip to part of its picture, or mirror it left and right or upside down. Captions keep clear of faces after both.
- Twenty filters, your own `.cube` color files, and per-clip color: brightness, contrast, saturation, warmth, tint, highlights, shadows, sharpen and fade.
- Green screen: pick the color to remove, even from an unevenly lit screen, with soft edges and its glow taken off the subject.
- Cut a clip to a circle, rectangle, band, half, heart or star, soft-edged, turned or inside out.
- Twelve more blend modes, and arrow, star, triangle, heart and speech bubble shapes.
- Move, scale, turn and add effects to clips on the main track, and pick what shows behind them: the picture blurred, an image or a gradient, also in place of black bars.
- Animate clips, pictures and stickers in, out and on a loop; text gets the same loops, a length for its animation, and zoom, spin, blur, bounce and flip.

- Type words and get a voice-over: `veecut say "…"` puts it on the timeline, with captions in exactly your words. English and Filipino voices run on your computer, free and offline after one download that VeeCut asks about first. `veecut voices` lists them, and you can add your own voice.
- Turn a script into a finished explainer or documentary without recording anything: `veecut edit --script script.txt --voice Ximena --broll …`.

### Changed

- A project that uses anything new since 0.3.1 is saved in project format 5. Older versions say it needs a newer VeeCut instead of dropping parts of it. Other projects are saved exactly as before.

### Fixed

- An edit handed to DaVinci Resolve or Final Cut Pro no longer plays the sound of clips over the main track, which is silent in VeeCut.
- Simple edits without an agent: `veecut do "cut the pauses and add captions"` understands plain English and Taglish, `veecut do` suggests what to improve next with real numbers, and `veecut do --list` shows all 28 actions. Each request is one step to undo.
- Agents get the same as the MCP tools `do` and `actions`, so a common change takes one call instead of five to thirteen. MCP clients also list ten ready requests.
- Make an edit a length you choose. VeeCut keeps the strongest whole sentences, in order.
- Six caption looks by name, and fixing a misheard word everywhere it shows.
- A quiet music bed in the built-in sounds, for when you have no music of your own.
- A box under the picture where you say what should change, in English or Taglish. VeeCut does common edits itself, free and without an agent; everything else goes to the agent you connected. It suggests the next steps for your edit, and `/` lists everything it can do.
- Point at what you mean: circle a spot, click a clip, drag along the times, or type `@` and pick a clip, a caption or a file. Or press the microphone and say it; your computer writes it down.
- What a request changed, in plain words with times to jump to. One Undo takes all of it back and puts your words back in the box, also after an agent saved many times. It asks first when you edited since.
- Compare shows both edits at the same moment of your footage, also after a cut, and steps from one change to the next.
- Your earlier requests in a drawer: go back to before any of them, or use the words again.
- Requests wait in line while one runs, and you can go on editing.
- A menu for the shape of the video under the picture, and a menu on the project's name to rename it, open its folder or go back to an earlier version.
- A Reduce motion switch in Settings. VeeCut follows your system until you use it.
- Report a problem in the help menu copies the details and opens the page for them.

### Changed

- First steps is a small card that ticks itself. Close it once and it stays closed.
- The editor has a new look, with icons, cards you can look at before you add them, and fewer words. A plus on every card puts it at the playhead.
- Messages appear over the picture and go away by themselves. Errors stay until you close them.
- Tracks with nothing on them stay hidden until you drag something in.
- The keys for the tabs follow their new order: Cmd+1 Media, Cmd+2 Audio, Cmd+3 Text, Cmd+4 Captions, Cmd+5 Looks.
- Settings for the selected item use one kind of row. Double-click a slider to reset it.

## [0.3.1](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.3.1) - 2026-12-24

### Fixed

- One lost connection no longer makes Higgsfield fail when you connect it, load its models or check a price. VeeCut asks again beside the silent request and takes the first answer. It never repeats a request that spends credits.

## [0.3.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.3.0) - 2026-12-23

### Added

- Connect only the agents you want: Claude Code, Codex, Antigravity, OpenCode 1 and 2, Hermes, Gemini, oh-my-pi or any other agent that speaks ACP. You can also use VeeCut from an agent in any folder.
- Captions for an edit you made by hand, and a search that finds spoken words so you can play or cut that line.
- Choose the spoken language in Studio. Detection now listens along the whole recording and recognises Taglish, which used to come back translated into English.
- Music and built-in sounds from the Audio tab.
- Small pictures of your footage on the timeline, and the whole phrase on each caption block.
- Select several items at once to move, duplicate or delete them, or to ask an agent about them.
- Versions: go back to an earlier save of your project.
- Hand an edit to DaVinci Resolve or Final Cut Pro as FCPXML, with the captions as an SRT file. Titles and zooms that VeeCut draws stay behind, and it tells you which.
- Try one part of a style before you apply it, compare that part across styles, and save your own mix.
- Click anything on the paused picture to select it, drag a title or a picture-in-picture where you want it, and double-click a title to change its words.
- Reframe a shot by clicking the subject, and set the length of transitions in frames.
- Export a short section as a test, preview other shapes before you export, and find earlier exports.
- Compare your edit before and after an agent changed it.
- A crash log, and "Copy details for a bug report" in the Shortcuts window. VeeCut sends nothing by itself.
- Downloads come with licence notices, a checksum and a signed record of the commit that built them.

### Changed

- No agent is chosen for you. Agents you had already set up stay connected.
- Skills no longer update by themselves unless your settings turn that on. VeeCut tells you when a newer version is there.
- Higgsfield stays off until you connect it, for agents too, and they cannot spend credits until you allow it. Through VeeCut they also cannot install skills or write files outside the workspace.
- Clicking the picture pauses the video or selects, and no longer starts a note to the agent. Press Point under the picture to circle a spot for the agent.
- The picture follows while you scrub and trim. Zoom follows the pinch, the wheel and the playhead.
- Captions and hook text rely on their outline, without a dark box behind them. A hello, such as "Hi everyone", is no longer picked as the hook.
- Movement in the app follows your system's reduced motion setting.
- Preview sound starts sooner on long edits, and exports take less time.

### Fixed

- Split, trim to the playhead and Delete no longer fail, or cut the titles and music over a clip.
- Quitting saves your last edit, and VeeCut asks before it stops an export.
- Speech to text no longer gets stuck repeating one phrase, and a crash in the speech model no longer closes the editor.
- A line you say again straight away is cut, also when there is other speech around it.
- Long edits with hundreds of clips export and play.
- Exports carry the correct colours, and HDR phone video looks right.
- Exports to exFAT drives work.
- VeeCut says when a recording has a second sound track, such as a separate microphone, because it uses the first.
- Captions appear on every copy of a clip you repeat.

### Security

- VeeCut no longer passes the API keys saved in a workspace to agents.
- OpenCode agents no longer have an unrestricted shell.
- VeeCut tells Gemini to trust a workspace only when it holds nothing but VeeCut's own settings.
- VeeCut no longer uses a `GROQ_API_KEY` that you set for another program.
- Skill downloads use HTTPS only and stop at a size limit when they unpack.

## [0.2.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.2.0) - 2026-12-11 (pre-release)

### Added

- A guided first edit, with a sample recording that needs no internet connection.
- Drag media, text and styles into the edit, or use only one part of a style, such as its captions or music.
- Copy or rename a project, and find media that moved.
- Pictures and video from Higgsfield, with the price shown first.
- Agents say why a run failed, and another agent can take over if you set one.

### Changed

- Studio starts playing sooner on long projects, and export is about 25% faster.

### Security

- A workspace's `.env` file can only hold provider keys. In 0.1.0 it could also choose which programs VeeCut runs, so a workspace from someone else could run code on your computer.

## [0.1.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.1.0) - 2026-12-04

### Added

- The first release: recipes for ten kinds of video, a desktop editor, the `veecut` command and an MCP server for coding agents, all working on the same project.
- A catalog of community video skills and three built-in styles.
- Downloads for Apple Silicon Macs and Windows x64.
