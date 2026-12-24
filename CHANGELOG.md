# Changelog

What changed in VeeCut Studio, newest first, in the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## Unreleased

### Added

- Change a clip's speed and its length follows: `set_speed` in `veecut ops` and over MCP keeps the part of the video you chose, moves everything after it, and keeps captions, text and sounds on the picture they belong to.

- A video laid over the main one can be heard: set `heard` on it, for reactions and picture in picture. It keeps its volume, fades and speed, and a voice in it turns the music down.
- Clean up the voice in one clip, from a little to completely: `clean` takes hiss, hum and traffic away and evens out the words. It is worked out once for a recording, so playback starts right after a change.
- Record a voice-over from your microphone with `veecut record`. It counts to three, shows how loud you are and puts the take on the voice track. The recording stays on your computer.
- Save only the sound of an edit: `veecut render --audio talk.mp3`, or `.m4a` or `.wav`. It sounds exactly like the video.
- Calm music that VeeCut plays itself, free to use anywhere: `veecut music pads`, `plucks` or `beat`. It is made for the length of your edit and ends with it.
- Search free music and sound effects: `veecut find "calm piano" --music` and `--sounds` show only what a published video may use, and keep the credit line.
- Nine voices for a clip: deep, high, robot, phone, megaphone, radio, echo, cave and underwater. The words stay on the picture.

### Changed

- A project that uses anything new since 0.3.1 is saved in project format 5. Older versions say it needs a newer VeeCut instead of dropping parts of it. Other projects are saved exactly as before.

### Fixed

- Speech with **Clean up voice** on came 25 ms after the picture. It is on the picture now.
- The last moment of a clip with a changed speed is no longer silent.
- The sound of an edit with a crossfade over music could end early.
- Music under somebody who speaks quietly was louder than the voice. It stays below it now when you add it.
- An edit handed to DaVinci Resolve or Final Cut Pro no longer plays the sound of clips over the main track, which is silent in VeeCut.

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
