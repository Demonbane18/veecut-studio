# Changelog

What changed in VeeCut Studio, newest first, in the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## [0.7.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.7.0) - 2027-01-02

VeeCut can cover names and links on a screen recording, and its first cut of one is calmer if you like. Edits you made before open and look the same.

- **Hide names and links on a screen recording.** Say "blur the names", "hide the links" or "hide Maria Santos", also in Taglish. VeeCut reads the recording on your computer, covers the text wherever it shows and follows it while the page scrolls. It also does @names, email addresses and phone numbers. It tells you which names it covered and which lines may be names too. Watch the video before you post it: names can be misread, and faces and pictures are not covered. On a Mac and on Windows.
- A project with covered text opens only in this version and newer ones, because an older one would show the text again.
- A recording that has captions in its picture already, as some recorders and other editors add, no longer gets a second set over them. VeeCut says so, and a screen recording then stays full size. "Add captions" still adds them.
- "Cut less", "too many cuts" or "ibalik yung mga pause" brings back the short pauses of a first cut. Mistakes stay out.
- "Only cut the long pauses" and "long pauses lang ang tanggalin" do that now. The second one cut the short pauses too.
- A calm pace, which cuts only pauses of 1.5 seconds and more. Choose it for one edit, or with `veecut style set pace calm` for all.
- "Make the screen bigger", "edge to edge" and "full screen yung video" show a screen recording full size, with the captions over it.
- VeeCut understands more requests without an agent, such as "lagyan ng soft music sa likod", "make him louder", "lagyan ng ending na Salamat sa panonood" and "gawing puti at dilaw yung text".

## [0.6.2](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.6.2) - 2027-01-01

Please update if you use OpenCode or pay a model provider with a key: this closes a security hole that every earlier version has. Edits you made before open and look the same.

- **Security:** OpenCode, also for a provider with a key, works only through VeeCut's own tools now when VeeCut starts it. It has no shell of its own unless you turn on Free hand, and OpenCode settings in your home folder or your environment no longer change what it may do.
- On Windows, edits with about 30 clips or more can be exported when `ffmpeg` on your PATH is a `.cmd` launcher. They failed with "The command line is too long."
- Agents without a shell of their own can change your lasting style, with the new `style` tool.
- On Windows, saving, undo, redo and an export over an earlier one wait up to two seconds while another program has the file open. They failed at once. Version 0.6.1 did this only for new files. What that program saved to your project during the wait is kept.
- When the editor cannot save a change, it tries again by itself until it can. It used to wait for your next edit.
- On Windows, a finished export is no longer lost when another program opens the new file for a moment just as it is done.

## [0.6.1](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.6.1) - 2026-12-30

- If a voice-over fails to save, VeeCut keeps the recording and shows its location. Reopen the project and go to **Audio > Record** to recover a readable take. Failed conversion leaves earlier takes alone.
- If a finished export cannot replace an earlier file, VeeCut tries to save a numbered copy beside it. The error tells you where the copy went.
- On Windows, VeeCut retries for up to two seconds when another program briefly holds a new clip, export or project file open.

## [0.6.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.6.0) - 2026-12-30

Please update: this closes a security hole that every earlier version has. Requests also go to whichever connected agent can work, and you can pay a model provider with your own key. Edits you made before open and look the same.

- **Security:** a workspace that somebody sent you could start a program of theirs when a request in it went to OpenCode, with settings hidden in its `.veecut/agent-config` folder. VeeCut now keeps those settings in its own folder, and checks, lists models and signs in there too.
- OpenCode, when VeeCut starts it, can no longer read `.env` by calling it `.ENV` on a Mac, search inside it, put a key from your environment into a command or write a file with `>`. Claude, when VeeCut starts it, reads only the workspace's files; it could read any file before. No agent starts in a workspace with a link that leads to your keys, and the commands of an agent work in no other workspace.
- There is no default agent any more. A request goes to the first agent you connected that can work, and when that one is signed out or at its limit, the next one goes on. Before, VeeCut stopped there unless you had set backups. **Use first** on a card, or the agent's name in the prompt box, changes the order. Your default and backups from before keep their places.
- **Pay with a key.** Paste a key from DeepSeek, OpenRouter, OpenAI, Anthropic, Google, xAI, Mistral, Kimi, Z.ai or Alibaba in Connections, or run `veecut connect deepseek`. Its models work through OpenCode and show their prices. Such a provider works only when none of your other agents can, unless you put it first.
- Grok Build and Qwen Code can take your requests, next to the agents there were.
- When OpenCode stops offering the free model you had chosen, such as GLM 5.3 Flash, VeeCut goes on with another free one that keeps no prompts. It used to stop and ask.

## [0.5.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.5.0) - 2026-12-28

Your agent can design its own graphics now, and speech to text works on more Windows PCs. Edits you made before open and look the same.

- **Free hand** lets your agent design by itself. Turn it on under the agent's name in the prompt box: it can write its own motion graphics with HyperFrames, use ffmpeg and scripts, and put the result on the timeline as a clip you can move and undo. macOS locks your recordings, other edits and keys while it works. Off by default; for Claude, Codex and OpenCode on a Mac. In a terminal: `veecut agent "..." --free-hand`.
- Styles and skills are used only when you pick them. Claude, Codex and OpenCode are no longer given the ones that are just installed, so they cannot shape a video you did not want them in.
- Name a style or skill in the prompt box and VeeCut lists what goes with it, such as Minecraft animation skills for a Minecraft style. Nothing is added until you add it. In a terminal: `veecut skills recommend --for NAME`.
- The install notes inside the Mac and Windows downloads no longer ask you to install FFmpeg first. VeeCut offers to get it when it is missing.
- Speech to text in the Windows download no longer needs AVX-512, which most PCs lack and without which it stopped. It needs AVX2 now, which most PCs since about 2013 have. On one without it VeeCut says so before it downloads the speech model, and points to Groq.

## [0.4.0](https://github.com/Demonbane18/veecut-studio/releases/tag/v0.4.0) - 2026-12-25

VeeCut is a full editor now, with a box where you say what should change and voices that read a script, all on your own computer. Edits you made before open and look the same.

### The app

- A new look: pictures and moving cards in place of lists of names, few words, and a logo of its own.
- One box to start from. Drop in a recording, a folder of clips, a song or pictures, paste a script, or type what you want in English, Filipino or Taglish. VeeCut works out which of the ten kinds of video it is, asks for what is missing and makes a first cut. Nothing recorded yet? Try the sample.
- Nothing to install first on a Mac or a Windows PC. When ffmpeg is missing, one button on the start screen gets it for VeeCut.
- Every card on the left has a plus that puts it at the playhead. You can also drag it to the picture or the timeline. Settings on the right show what fits the thing you selected, or are for the whole video.
- Search, duplicate, rename and delete projects on the first screen. Deleted ones go to the Trash. Earlier versions are pictures named after what changed.
- In Media, run the pointer across a video to look through it, sort your files, and add a whole folder.
- Export shows your own video in every shape first, about how large the file will be, and how long it still takes. New: 4K, only the sound (`.mp3`, `.m4a`, `.wav`), a captions file and a cover picture. Afterwards you can play it, make it louder, show it in its folder or copy it.
- VeeCut saves the words you are still typing, and asks before it closes on anything that is still running.
- Text size and less motion in Settings, a search in the list of shortcuts, and **Report a problem** in the help menu. First steps is a small card that ticks itself and stays closed once you close it.

### Better first cuts

- A podcast shows whoever speaks, by the microphones or by the mouths, with one camera or up to four. A camera that started late or stopped early shows only while it was recording. Type "show the other camera here" to change it.
- Best moments makes clips that make sense by themselves, a question with its answer, and keeps the speaker in the picture. Each clip has its own list of what to check. `--about "navigation"` makes clips about one thing.
- A vlog or a promo needs no song: VeeCut makes the music. Vlogs, promos and music videos show each clip at its liveliest moments, never the same seconds twice, and keep the shape they were filmed in. A song without a lyrics file gets one caption for each line that is sung.
- Tutorials keep the whole screen in a tall video. Their captions go where nothing is written, or under the screen.
- A faceless video has a moving background in colors that suit the subject. It can look for free pictures of what the script is about and the things you name, and leaves out what is not sure to fit. A street in a story from the Philippines is not one in London. Footage begins past its title card.
- "Make it shorter" keeps the first line, whole thoughts and answers, and stays under the time you say. A lesson still goes from its first step to its result.
- An answer you gave twice is found, also in other words, and the second one stays. An opening title is a whole line that says something, in English or Tagalog, or there is none.
- A long talk is ready sooner, and VeeCut listens to the same recording only once.
- A shortened podcast ends with the end of an answer. Larger captions stay off slides, and a tall music video is aimed at what each shot is about.
- Change what a made voice read: **Another voice** has the script read by somebody else, **Say it differently** changes the words, and one more sentence makes the video longer. Captions and pictures stay on their words.
- A tall video keeps the whole face of somebody who sways, and a name tag stays beside its person when the video gets shorter.

### Cut and arrange

- Drag clips into another order and their captions, titles and sounds go along. Lift a clip up to lay it over the video, draw a box around things, change or group them together, lock a track, or paste only a look.
- Freeze, reverse, five speed curves, stabilize, crop with handles, mirror and turn. Change a clip's speed and what comes after it moves along. Replace its file and keep its length, place and look. Music shows its beats, and one button moves your cuts onto them.
- Edit on the picture: drag to move, corners to size, a handle to turn, and lines that help you line things up.
- Another ratio keeps a screen recording whole and leaves your own crops and zooms alone. VeeCut names the shots that lose a lot.

### Looks and effects

- 23 transitions, 25 effects, 20 filters and 178 stickers you can search in English or Tagalog. Your own `.cube` color files and pictures work too. Save a text style, or the look of a whole video, and use it again.
- Blur or remove the background behind a person, for the whole video, or put words or a picture behind them. VeeCut says first how long it takes.
- Smooth skin, on every skin color, with pores, eyes and hair left as they are.
- Green screen: click the color on your footage. Color for one clip, from brightness and contrast to warmth, tint and sharpness.
- Cut a clip to a circle, heart, star or other shape, and choose what shows behind it: the picture blurred, a color, a gradient or an image. There are arrow, star, heart and speech bubble shapes to add, and 12 more blend modes.
- Clips, pictures, stickers and text come in, go out and keep moving, and diamonds let you make a move of your own.

### Captions, voices and music

- Thirteen caption looks, shown with your own words. Captions keep off faces, titles, stickers and what is written on a screen, or stay where you put them.
- Cut by the words: select what was said and press Cut, or take out all pauses at once. Fix a misheard word everywhere.
- Read and save `.srt` and `.vtt` files, with a second language as a smaller line below. Your agent can write the translation.
- Type words or a script and a voice reads them, free and offline, in English, Filipino and seven more languages. VeeCut asks before it downloads a voice (68 MB for English, 2.0 GB for the others). You can make one from twenty seconds of your own reading.
- Record a voice-over while the picture plays. A take is never lost, also when the app closes in the middle.
- Clean a voice of hiss, hum and traffic, or make it deep, high, robot, phone, radio and more. A video laid over yours can be heard too.
- Five kinds of music that VeeCut plays itself, free to use anywhere and as long as your video, and a search for free music and sounds that shows only what a published video may use.
- Voices, songs and sounds from Higgsfield, for credits of your own account. You see the price first, and the same words in the same voice are paid once.

### Say what should change

- The box under the picture does 66 common edits by itself, free and without an agent, in English and Taglish: "cut the pauses and add captions", "gawing 15 seconds", "when she says dramatic, zoom in". `/` lists everything it can do, and it suggests next steps for this edit or for what you selected.
- It does what the buttons do, too: "undo", "split here", "cut the pauses and export it". "Make it better" gets you three things to try.
- When it can't do what you typed it says why, such as "There is no clip 40.", or offers the closest edits. When a word is said twice it asks which one.
- Point at what you mean: circle a spot, click a clip, or type `@`. Or say it; your computer writes it down.
- It tells you what changed, with times to jump to. Compare shows both edits at the same moment. One Undo takes the whole request back and gives you your words again.
- Bigger wishes go to the AI agent you connected. If you have none, nothing is sent. Connections begins with the one that is free without an account.

### Command line and agents

- `veecut do "cut the pauses"` does the same edits in a terminal, and `veecut do` alone suggests what to improve next. `veecut do background` changes the moving background of a faceless video.
- `veecut edit` looks at your files, chooses the kind of video and says why. It takes a folder, several recordings or a script, `--broll` takes a folder too, and it says everything that is missing before it starts.
- New commands: `clip`, `beats`, `sticker`, `list`, `music`, `say`, `voices`, `record`, and `doctor --ffmpeg`. `render --aspect` makes another shape the way the app does.
- `veecut transcript` reads like your edit, without the words you cut. `--source` has the whole recording, and `transcript-search --source` searches it. `veecut style set` names the settings there are when you misspell one.
- Over MCP, agents get `do` and `actions`. Ten common requests took a careful agent 80 calls before and 17 now. `status` is shorter; `--captions` adds the words.
- An agent stays on the project you asked about, and Stop ends everything it started. `veecut agent` says which model answered and how many changes there were. `veecut undo --times 3` takes back three.
- Through VeeCut, an agent uses only files in the workspace and only free voices until you allow paid ones, and never opens your microphone.

### Changed

- **Auto-edit** is now **Make a first cut**, and **Skills** is **Styles**. Files you drop stay where they are and are no longer copied to `inbox/`.
- The keys for the tabs follow their new order: Cmd+1 Media, 2 Audio, 3 Text, 4 Captions, 5 Effects, 6 Transitions, 7 Looks, 8 Stickers. Five seconds back and forward are Shift+J and Shift+L.
- Name tags, end cards and captions of new edits have no dark box behind them.
- An export is named after your project, and a new project no longer after a camera's `IMG_0130`.
- A project that uses something new is saved in project format 5. Older versions say that they are too old for it, and lose nothing.

### Fixed

- A crossfade no longer brings back what you cut out. Put it on again in an edit you already have.
- A quiet recording keeps its words. A microphone far away made VeeCut cut most of the speech.
- After every edit that cuts speech, VeeCut listens to the result and names the words that may be cut off.
- Captions stay on their words when you cut, move, freeze or change the speed of clips. They keep one size, and "bigger captions" makes them bigger. Long recordings keep their full stops.
- A first cut no longer starts on a title card, and no clip in it is shorter than 0.4 seconds.
- Music never makes a video longer, never leaves a hole when it repeats, and stays below a quiet voice. One loud moment no longer makes the whole video quieter.
- Speech with Clean voice on came 25 ms after the picture, and the sound of an edit with a crossfade over music could end early. An edit for DaVinci Resolve or Final Cut Pro no longer plays the sound of clips that are silent in VeeCut.
- A download goes on by itself when the connection breaks. Found files come only over an encrypted connection.
- A script can no longer come from a hidden file such as `.env`, or through a link out of the workspace, and a sound you save never replaces a recording of yours.
- A project from somebody else cannot fill the disk or the memory, and commands that VeeCut suggests are safe to paste whatever is in a file's name.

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
