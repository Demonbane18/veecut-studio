# The desktop editor

`veecut studio` opens the editor on your workspace, the folder that holds your recordings and projects. `veecut studio -p PROJECT` opens one project. The macOS app does the same with the workspace `~/Movies/VeeCut`.

## Start an edit

The welcome screen lists your projects and the files in `inbox/`. With no projects yet, it shows only what you need for the first one.

1. Drop in a recording, choose one, or press **Try the 28-second sample**. The sample needs no speech model and no network. `veecut sample` puts the same recording in `inbox/`.
2. Pick the [kind of video](recipes.md). **More options** has the shape, a style, the spoken language and the project name. VeeCut detects the language, Taglish included. If a draft comes back in the wrong one, choose it here; the workspace remembers it.
3. Press **Auto-edit**. It runs the recipe and opens the draft in the editor, without rendering a video. **Edit by hand instead** opens the whole recording without automatic cuts or captions.

A file without the picture or sound that kind needs is refused before Auto-edit starts. Cancel during Auto-edit keeps the chosen file.

**First steps**, in the help menu (?) at the top right, walks a first edit in six steps, from adding a recording to the exported file. It opens after your first Auto-edit until you press **Don't open by itself** (`[studio] guide = false` in `~/.veecut/config.toml`).

Need a second version, say a 16:9 cut of a 9:16 edit? Right-click a project on the welcome screen and choose **Make a copy**, or run `veecut copy --name "Wide version"`. The copy has the same edit and points at the same media; the original stays as it is. The same menu renames a project.

## Check the first draft

**1 to check** in the top bar opens what Auto-edit was unsure about. The button with a time plays that part, and **Fine** clears the note. **What VeeCut did**, under First steps, says what it changed in your recording.

An automatic hook is always a complete short sentence. If none fits, Auto-edit leaves the hook out and asks for a line in review.

Talking-head Auto-edit keeps face boxes over time and places captions clear of the mouth and chin through crops and punch-ins. It moves or shrinks crowded pages, tries an upper slot clear of the hook, and reports pages it cannot safely show or check. Older projects need Auto-edit again to collect face data.

## The window

- **Top bar.** Your projects, the name of this one with its menu (rename, earlier versions, open folder), a small cloud that shows it is saved, help, settings, your agent and **Export**.
- **Left card.** What you can add, in five tabs: Media, Audio, Text, Captions and Looks. The plus on a card, or a double-click, puts it at the playhead. You can also drag it to the picture or a track.
- **Middle card.** The picture, then the clock, play, the shape of the video and full screen (F). Click the clock and type a time like `0:04.25`, or a frame time like `00:00:04:08`, to go there. The box under it is where you ask an agent for a change.
- **Right card.** Settings for what is selected, in tabs, or for the project when nothing is. With several of a kind selected, a change goes to all of them. Double-click a slider or its name to reset it. **Kind** only names the edit; it does not cut the video again.
- **Bottom card.** The tools and the timeline. A tool is dimmed when it does not fit what is selected. Empty tracks stay hidden and appear when you drop something on them.

Drag the space between the cards to resize them. **Settings** has the text size (Small, Medium or Large), Reduce motion, Connections and Skills. Point at an icon to see its name and key.

Pause to check fine detail on high-resolution screens. After a change to color, framing or caption style, the last sound mix can be used again, so you don't have to wait for it. With **Reduce motion** on, nothing in the editor slides or fades. It follows your system (**Animation effects** on Windows) until you choose it in Settings.

Turn on **Safe area** (G, or in the menu of shapes) to see where to keep text clear of the edges. It never appears in the video.

## Cut and arrange

The timeline has the magnetic main track, overlay, text, caption and audio tracks. You can mute or hide a track, but you can't add or lock one by hand yet.

- Main clips show pictures from the footage, the sound and the words under them. On a recording longer than about a minute at 1080p, a picture can be a few seconds early.
- Pinch, or hold Cmd/Ctrl and scroll, to zoom around the pointer. The picture follows while you scrub and trim.
- S splits at the playhead. Q and W cut off the clip before or after it. None of them cuts the titles, captions or music over the clip.
- Right-click a clip to split, duplicate or delete it. D selects the clip under the playhead.
- Shift-click adds to the selection, and the right card then offers Duplicate, Delete and Ask for all of it, and the settings its items have in common. Drag one item to move all of them by the same time. Main clips stay where they are, because they sit back to back.
- The magnet (N) turns snapping on or off. Hold Shift to turn it off while you drag.

In **Media > Files**, search filenames or Higgsfield prompts. Drag a file onto a track or press its plus. You can also drop files from your computer onto the window. A sound shorter than a second reads "under 1 s".

Moved or renamed a recording? Studio names the missing file and offers **Look in** for a folder. `veecut relink` (or `--in DIR`) does the same from the terminal, `veecut status` marks the file MISSING, and agents have a `relink` MCP tool. VeeCut matches by file name, refuses a different kind of file or a shorter one, asks when two files fit, and Undo takes it back.

## Captions

An edit you made by hand has no captions at first. Open **Captions** and press **Add captions**. VeeCut listens to the recordings in the edit and writes what is said, timed to the words. You can go on editing meanwhile, and one Undo takes the captions back. `veecut captions --rebuild` does the same from the terminal.

- **Captions > Style** has how they look. **Words** has the page at the playhead: **Previous** and **Next** find another, **Edit words** opens it at the right.
- **Captions > Lines** searches spoken words, so you can play or cut that line. See [Cutting a phrase](agents.md#cutting-a-phrase).
- **Words a page** and **Letters a line**, under **For the next rebuild**, take effect when you rebuild.
- Captions and hook text have an outline, so they read on any picture without a box. Text without a clear outline gets a dark or light box only where the footage would make it hard to read. Your colors are never changed.

A clip you drag to another place takes its captions, titles, overlays and sounds along. After duplicating a spoken clip, choose **Captions > Words > Rebuild from speech**. Compare the current pages with the proposed words and times. When a page starts and ends at the same time in both lists, **Keep** preserves its current words, word timing and emphasis. **Keep all matching** does this for every such page. **Rebuild captions** replaces the rest of the first caption track, including manual edits. **Cancel** leaves everything alone. Undo restores the previous pages.

`veecut captions --rebuild -p SLUG` rebuilds the first caption track without a review and says how many pages were added, removed, retimed or reworded. Add `--keep-matching` to keep the current words wherever a page still starts and ends at the same time. Use `veecut undo -p SLUG` to restore the previous pages.

## Music and sounds

The **Audio** tab has two parts:

- **Music** lays a file under the whole edit. It repeats when it is short and gets quieter while someone speaks. Under it, **Levels** has voice cleanup, how much the music goes down under speech, and the loudness of the finished video.
- **Sounds** plays each sound of the [sound kit](recipes.md#the-sound-kit). Its plus puts it at the playhead.

## Text

Each card in **Text** shows its style. Press its plus to add it at the playhead, or drag it onto the timeline to place it at that time. They include Keyword, Chapter, Shock, Black card, Mega, Marker and Meter. Marker wipes a highlighter band in behind its words. Meter is a twelve-segment bar that fills over the item's length, so one that spans the video shows story progress.

## Edit on the picture

Click something on the picture to select it. Drag it to move it, a corner to size it, the round handle to turn it, and a side to make a framed clip or a shape wider or taller. It goes on the middle and the edges when it is near them, and Shift keeps it on one line. The footage behind everything moves once it is selected. Captions move and grow together.

Double-click a title or a caption to type over it. Cmd/Ctrl+Enter or a click elsewhere keeps the words, Escape puts the old ones back. With Option/Alt, the arrow keys move what is selected by one pixel of the video, with Shift by ten.

## Clips

- **Video** has the size and place, and **Fill** or **Whole**: whole leaves room for the **Background**, which is the footage blurred, a color, a gradient or a picture. **Crop** shows the whole footage with handles for the part you keep. You can mirror it, round the corners of a framed clip, or cut it to a shape.
- **Cut out** takes a **Person** out of what is behind them, on any clip or picture. The first use downloads a 26 MB model. It is slow, minutes for a few seconds of video, and says how long is left; you can go on editing or stop it. **Words behind them** puts huge words between a person and the background, see [Cut-out and the mega word](recipes.md#cut-out-and-the-mega-word). For a **Green screen**, click its color on the footage.
- **Speed** changes how long the clip is. **Curve** starts or ends fast, or slows down in the middle, and **Backwards** plays it in reverse. The sound keeps its pitch.
- **Audio** has the volume, fades, **Clean voice** and voice effects. A clip over the main track is silent until you turn on **Play its sound**.
- **Motion** has moves in, out and on a loop; the picture plays the one you choose. **Camera** pushes in, pulls back, pans or tilts over the whole clip, and **Zoom in here** starts a zoom at the playhead. **Transition** sets how the clip begins, and **On every cut** gives all cuts the same. On overlay tracks it is called **Entrance**.
- **Keyframes** make a move of your own: press the diamond, go to another moment and change the size or place.
- **Color** has filters, your own `.cube` files, adjustments and treatments such as halftone. **Apply to all clips** gives them to the whole track. **Looks > Look** has the colour of the whole video.

Shapes have no moves in and out of their own yet; use keyframes for them.

For whole looks, read [Styles and skills](styles.md).

## Footage, rights and generated media

**Media > Footage** searches the free footage providers and shows thumbnails. Filter by All, Videos or Pictures. The list of sources is folded. Pexels stays off until you connect it: open **Sources**, press **Connect Pexels** and paste a free key from pexels.com/api. VeeCut checks the key with Pexels and saves it in the workspace `.env` (or set `PEXELS_API_KEY` yourself).

Each result shows its licence, author, length and why it is flagged, if it is. **Add to files** downloads it into the project. **Add at playhead** also places it on the B-roll track (2 s for a picture, up to 3 s for a video). Downloads run in the background and can be undone. If one source does not answer, the panel says so in plain words and still shows the other results. If none answers, it asks you to check your internet connection.

**Media > Rights** lists every found file with its provider, licence, author and a button to open its page. **Approve rights** clears a flag. **Flag for review** adds one with your reason. Credit lines for the video description sit below, with **Copy credits**. The rules are in [Found footage and rights](recipes.md#found-footage-and-rights).

**Media > Generate** makes pictures and video with your Higgsfield account, if you connect it. See [Pictures and video with Higgsfield](generate.md).

## Saving and earlier versions

Studio saves as you work, and every way of closing it saves your last edit. It asks before it stops an export, an Auto-edit, Add captions or an agent.

**Earlier versions** is in the menu of the project's name. VeeCut keeps the project's last 50 saves, yours and your agent's, with their age and contents. **Go back to this** is one step that Undo takes back.

## Ask an agent

An agent is optional, and none is connected at first. [Work with a coding agent](agents.md) explains how to connect one, what it gets and what it may do.

- Type in the box under the picture (Cmd+K) and press Enter. Shift+Enter starts a new line.
- A request is about what is selected and the moment of the playhead. To ask about one thing, select it first, or right-click it and choose **Ask agent about this**. Selecting something else won't redirect the draft. A picture stays on your computer unless you choose to share it.
- The agent changes the edit and the preview follows. It renders or opens a video only when your request asks for one.
- While it works, the box shows the step it is on, the time and **Stop**. Afterwards it says what changed, with **Undo**, **Compare** and the full reply. The clock icon in the box has your earlier requests, and the agent's name has its model and effort. Checking an agent and signing in are on its card in **Connections**.
- When an agent or another program changes the open project, the timeline shows what it did: a green bar on each changed item and a green tick, with the seconds, where time was cut. **Show** goes to the first change. The marks go away with your next edit.
- **Compare** shows the saved edits before and after a request. Scrub both pictures together without moving your playhead. **Undo** restores the earlier edit if nothing else has changed since.

## Export

Press **Export**. **Best quality** is the default. **Quick draft** is faster and softer, for checking the edit.

- Choose Shorts, YouTube, Feed or Square. Drag below the preview to check other moments without moving the timeline. **At playhead** returns to your edit position. **Match project** restores the original dimensions, including custom sizes. Only the exported copy changes.
- After the export VeeCut checks the file (size, length, loudness, black frames) and keeps the result, with **Open video** and **Show in folder**, until the next export.
- **Cancel export** works while Studio finishes the sound. The current step may take a moment to stop. A cancelled export leaves previous videos untouched.
- If found footage is flagged and nobody approved it, Best quality lists it and waits until you approve each one or stop using it. Quick draft still works.
- If the edit uses Higgsfield pictures or video, Export reminds you to label realistic AI content.
- **Review notes** shows the first cut's open questions. **Check agent edits** shows failed or interrupted requests that may have left changes. **Back to export** or Esc restores your file name, folder, quality, shape and preview time. Reviewing a request never runs it again.

**Test a section** starts with five seconds around the export preview, or half the edit for short videos. Scrub to a frame and choose **Start here** (I) or **End here** (O). Both frames are included. **Export section** writes a separate `-section.mp4` to `outbox/` at the selected shape and quality. It leaves your full video name alone and doesn't finish the Guide. In the same window, **Ask agent** highlights those frames on the timeline and opens an empty note. Type what to change, then choose **Send** or **Queue**. The agent gets the times and preview size, not an attached picture or video. If the edit changes first, mark the section again.

**Previous exports** separates **Versions**, **Sections** and **Finals** in `outbox/`, including files rendered by an agent. Select a file to see its length, dimensions and whether it has an audio track. Older tests may appear under Versions. Matching lengths do not mean two cuts are identical. **Refresh** picks up new files. You can open a video, show it in its folder or copy its path. The list uses filenames, not approval or quality checks, and files saved under custom names or elsewhere may not appear.

## Go on in DaVinci Resolve or Final Cut Pro

**Export > For Resolve or Final Cut** saves an FCPXML file with the cuts, layers and sound, and your captions as an SRT file beside it. `veecut handoff` does the same from the terminal and writes to `outbox/`.

Not everything goes along. Titles, shapes, zooms, crops, transitions, animations, colour, effects, fades, cut-outs, backdrops, voice changes and the music getting quieter under speech stay behind. VeeCut tells you which of them your edit has.

We checked the file against Apple's format rules and with OpenTimelineIO, and every clip was within one frame of its place. We have not opened it in either editor yet. If something looks wrong there, please [tell us](https://github.com/Demonbane18/veecut-studio/issues/new/choose).

## When something goes wrong

An error stays over the picture until you close it. If VeeCut crashes, it writes a log to `~/.veecut/logs` and mentions it once at the next start. It keeps the newest five logs of each kind.

**Report a problem** in the help menu copies the details and opens [the page for them](https://github.com/Demonbane18/veecut-studio/issues/new/choose). You get the versions, your system, where ffmpeg is, the names of connected agents, the last error and the last crash log. Your home folder is shortened to `~`, and there are no keys, notes or project content in it. VeeCut sends nothing by itself; paste the text into the report.

## Keyboard shortcuts

Cmd on macOS, Ctrl elsewhere. Press ? for this list in the editor.

| Keys | Action |
| --- | --- |
| Space or K | Play or pause |
| J / L | Back / forward 1 second |
| Left / Right | Back / forward 1 frame |
| Shift+Left / Shift+Right | Back / forward 5 seconds |
| Up / Down | Previous / next cut |
| Home or Enter / End | Go to the start / end |
| S | Split the clip at the playhead |
| Q / W | Cut off the clip before / after the playhead |
| Delete or Backspace | Delete the selection |
| D | Select the clip under the playhead |
| Cmd+C / Cmd+V | Copy / paste at the playhead |
| Cmd+D | Duplicate |
| Option+arrow keys | Move the selection by a pixel, with Shift by ten |
| Cmd+A | Select all |
| Cmd+Z | Undo |
| Shift+Cmd+Z or Cmd+Y | Redo |
| Cmd+S | Save now |
| Cmd+E | Export |
| N | Snapping on or off |
| F | Expand the preview or return to the edit. Esc also returns. |
| G | Show or hide the safe area in the viewer and export preview |
| Cmd+1 to Cmd+5 | Open Media, Audio, Text, Captions or Looks |
| Cmd+F | Search styles in Looks, otherwise find media by filename or generation prompt. Esc clears the search. |
| Cmd+Shift+F | Find spoken words. Enter steps forward, Shift+Enter back. Esc clears the search. |
| M | Ask about this moment and the selected items |
| Cmd+K / Enter | Type a request to an agent / send it |
| Cmd+= / Cmd+- / Shift+Z | Zoom the timeline in / out / to fit |
| Esc | Cancel a drag, close a dialog or clear the selection |

## For development

`cargo run -p veecut-studio --example studio -- <workspace> [project.json]` starts the editor straight from the repository.

`cargo run -p veecut-studio --example kit` shows every button, row, card and menu the editor is built from, in one window.

Set `VEECUT_STUDIO_SHOTS=<empty directory>` and open a project at least 3 seconds long to save four screenshots: `00-paused.png`, `01-playback.png`, `02-playback.png`, and `03-agent.png` with the prompt box open. The editor then quits. This hook captures only the editor's own window and needs no GUI automation.

<details>
<summary>Options that change what the hook captures</summary>

They take effect only with `VEECUT_STUDIO_SHOTS` set. With a tab, a window or an error the editor saves only `00-paused.png` and quits.

| Variable | Effect |
| --- | --- |
| `VEECUT_STUDIO_TAB=media\|audio\|text\|captions\|looks` | Opens that tab of the left card, by the word under its icon |
| `VEECUT_STUDIO_TAB=footage\|sources\|generate` | Opens a part of Media; `sources` is Rights |
| `VEECUT_STUDIO_TAB=sounds`, `words\|speech`, `styles\|mixes\|look` | Opens a part of Audio, Captions or Looks; `speech` is Lines |
| `VEECUT_STUDIO_TAB=ask\|guide\|preview` | Opens the prompt box, First steps or full screen |
| `VEECUT_STUDIO_QUERY=<words>` | Searches `media`, `speech`, `styles` or `mixes`, runs the `footage` search (default `moon`), or fills the prompt of `generate` or `ask`. Captures wait for thumbnails. |
| `VEECUT_STUDIO_SELECT=<item id>` | Selects that item, so the right card shows it. Several ids go between commas. |
| `VEECUT_STUDIO_AT=<seconds>` | Moves the playhead there. With `speech` it selects the line at that time. |
| `VEECUT_STUDIO_CLICK=<name>\|<name>` | Presses these controls one after another, by the names a screen reader says, such as `Help\|Shortcuts` |
| `VEECUT_STUDIO_HOVER=<name>` | Then rests the pointer on this one |
| `VEECUT_STUDIO_SIZE=960x640` | Sets the window size in points (minimum 960x640) |
| `VEECUT_STUDIO_SAFE_AREA=1` | Shows the safe area in the viewer and export preview |
| `VEECUT_STUDIO_PICTURE=drag\|point\|type` | Holds the selected item halfway through a drag on the picture, turns Point on, or types in the selected title or caption |
| `VEECUT_STUDIO_SOURCES=1` | With `footage`, opens the Sources list instead of searching |
| `VEECUT_STUDIO_PART=captions` | With `styles`, compares one part across installed styles. Accepts any section name and an optional query. |
| `VEECUT_STUDIO_HIGGSFIELD=connection\|quote\|finished` | With `generate` and Higgsfield connected: its readiness, a price check, or an existing job. It never creates a job or signs in. |
| `VEECUT_STUDIO_NEW_KIND=explainer` | Without a project, captures the welcome screen for that kind |
| `VEECUT_STUDIO_DIALOG=connections` | Opens Connections, over a project or, with `VEECUT_STUDIO_NEW_KIND`, the welcome screen. `VEECUT_STUDIO_CONNECT=claude` (or another agent, `higgsfield`, `pexels`, `groq`) opens the terms on that card. Nothing is connected. |
| `VEECUT_STUDIO_DIALOG=versions\|shortcuts\|quit` | Opens that window; `quit` is the question before closing on a running export |
| `VEECUT_STUDIO_DIALOG=rebuild` | Reviews caption pages without applying them |
| `VEECUT_STUDIO_DIALOG=compare` | Shows the newest request with saved before and after edits |
| `VEECUT_STUDIO_DIALOG=review\|failed` | Shows the draft or request review reached from Export |
| `VEECUT_STUDIO_DIALOG=mix` | Shows the available style parts without saving a mix |
| `VEECUT_STUDIO_DIALOG=export` | Shows the export preview. Set `VEECUT_STUDIO_EXPORT_ASPECT` to `9:16`, `16:9`, `4:5` or `1:1` to preview a preset. |
| `VEECUT_STUDIO_DIALOG=section\|section-note` | Shows the test section around `VEECUT_STUDIO_AT` without writing a video, or an unsent request about it |
| `VEECUT_STUDIO_DIALOG=exports` | Shows this project's earlier videos without opening a player |
| `VEECUT_STUDIO_DIALOG=handoff` | Saves `outbox/handoff.fcpxml` for another editor and shows what it says |
| `VEECUT_STUDIO_DIALOG=kit\|kit-open\|kit-dialog` | Shows every part of the interface: at rest, with a menu and a popover open, or behind a dialog |
| `VEECUT_STUDIO_SKILLS=1` | Opens the Manage skills window |
| `VEECUT_STUDIO_ERROR=<message>` | Shows an error |
| `VEECUT_STUDIO_RELINK=<folder>` | Looks for missing media in that folder first |
| `VEECUT_STUDIO_DROP=<path>` | Hovers these files (several separated like `PATH`) over `VEECUT_STUDIO_DROP_ZONE=timeline\|picture\|files\|window` and saves `00-hover.png`, then drops them there and saves `01-dropped.png` |

</details>

To check the whole first edit in one go, run `VEECUT_STUDIO_FLOW=<empty directory> veecut studio` in a fresh workspace. The editor makes the sample clip, runs Auto-edit, plays three seconds without sound, tries and applies just the Arcade captions, exports at the default quality, checks the file, closes the dialog and finds the video again. It saves a screenshot of each step and exits with an error if a step fails. It needs no network, speech model or agent account.
