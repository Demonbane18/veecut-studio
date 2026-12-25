# The desktop editor

`veecut studio` opens the editor on your workspace, the folder that holds your recordings and projects. `veecut studio -p PROJECT` opens one project. The macOS app does the same with the workspace `~/Movies/VeeCut`.

## Start an edit

The first screen asks **What are you making?** Everything goes in that one box.

1. Drop in what you have: a recording, a folder of clips with a song, pictures, or a text file. Or paste a script, or type what you want, such as "make a vlog of our trip". English, Filipino and Taglish work. A vlog and a promo need no song: VeeCut makes the music, and the tile with the note changes it or takes a song of yours. No recording yet? Press **Try the sample**. It needs no speech model and no internet.
2. VeeCut works out the [kind of video](recipes.md) and shows it beside the button. Click it to choose another, or pick a kind from the pictures below. When something is missing, the box asks for it. The sliders icon has the shape, style, pace, spoken language, voice and name.
3. Press **Make a first cut**. The draft opens in the editor, without rendering a video. **Edit by hand** opens your files on the timeline without cuts, and **Start empty** opens an empty timeline.

A pasted script is read aloud by a voice on your computer. The first time, VeeCut says how big the download is and asks. Without pictures of your own, press **Find free ones** and VeeCut searches the [free sources](recipes.md#found-footage-and-rights) for words of your script, or leave it and the captions carry the video on a moving background. **Find pictures** among the next steps looks for them later. The background is a locked row at the bottom of the timeline. Hide it with the eye, or unlock it to change it. **Another voice** has the script read by somebody else, with everything kept on its words.

Your files stay where they are and are never changed. **Stop** keeps everything in the box, so you can try again. Anything else you asked for in the box waits in the prompt box of the editor; it is not sent until you press Enter. If VeeCut picks the wrong language, choose it under the sliders icon; the workspace remembers it.

**First steps** is a small card at the lower left that opens after your first cut. Its six steps, from adding a recording to the exported file, tick themselves. Where your files need the room, only the next one shows. It goes away when you open a window such as Export. Close it yourself and it stays closed (`[studio] guide = false` in `~/.veecut/config.toml`); the help menu (?) at the top right brings it back.

Need a second version, say a 16:9 cut of a 9:16 edit? Point at a project, open its menu (the dots) and choose **Duplicate**, or run `veecut copy --name "Wide version"`. The copy has the same edit and points at the same media; the original stays as it is. The menu also renames a project, opens its folder and deletes it. **Delete** asks first and moves the edit to the Trash. Your recordings and exported videos stay.

## Check the first draft

**1 to check** in the top bar opens what VeeCut was unsure about in the first cut, what **Check the video** found, and requests that stopped halfway. The time plays that part, and the circle in front ticks it off. **What VeeCut did**, under First steps, says what it changed in your recording.

An automatic hook is always a complete short sentence in English or Tagalog. If none fits, VeeCut leaves the hook out and offers **Add an opening title** in the prompt box.

The first cut of a talking video keeps face boxes over time and places captions clear of the mouth and chin through crops and zooms. It moves or shrinks crowded pages, tries an upper slot clear of the hook, and reports pages it cannot safely show or check. Older projects need a new first cut to collect face data.

## The window

- **Top bar.** Your projects, the name of this one with its menu (rename, earlier versions, open folder), a small cloud that shows it is saved, help, settings, your agent and **Export**.
- **Left card.** What you can add, in eight tabs: Media, Audio, Text, Captions, Effects, Transitions, Looks and Stickers. The plus on a card, or a double-click, puts it at the playhead. You can also drag it to the picture or a track.
- **Middle card.** The picture, then the clock, play, the ratio of the video and full screen (F). Click the clock and type a time like `0:04.25`, or a frame time like `00:00:04:08`, to go there. The box under it is where you ask an agent for a change.
- **Right card.** Settings for what is selected, in tabs, or for the project when nothing is. With several of a kind selected, a change goes to all of them. Double-click a slider or its name to reset it. **Kind** only names the edit; it does not cut the video again.
- **Bottom card.** The tools and the timeline. A tool is dimmed when it does not fit what is selected, and the three dots have the rest. An empty track takes no room; drop something above or below the others and it gets a track of its own.

Drag the space between the cards to resize them. **Settings** has the text size (Small, Medium or Large), Reduce motion, Connections and Styles. Point at an icon to see its name and key.

Pause to check fine detail on high-resolution screens. After a change to color, framing or caption style, the last sound mix can be used again, so you don't have to wait for it. With **Reduce motion** on, nothing in the editor slides or fades. It follows your system (**Animation effects** on Windows) until you choose it in Settings.

Turn on **Safe area** (G, or in the menu of ratios) to see where to keep text clear of the edges. It never appears in the video.

## Cut and arrange

The main video plays back to back. Above it are layers, titles and captions, below it the sounds. The icons at the start of a row hide it, mute it or lock it. A locked row stays as it is whatever you do.

- Main clips show pictures from the footage, the sound and the words under them. On a recording longer than about a minute at 1080p, a picture can be a few seconds early.
- Pinch, or hold Cmd/Ctrl and scroll, to zoom around the pointer. The picture follows while you scrub and trim.
- **Cut.** S splits at the playhead. Q and W cut off the clip before or after it. None of them cuts the titles, captions or music over the clip. Drag an end of an item to trim it.
- **Move.** Drag a main clip along the video to change the order; its captions, titles and sounds go with it. Drag it up and it becomes a layer over the video; drag a layer down to the main video and it goes in between two clips. Titles, layers and sounds move in time and between tracks of their kind. Nothing lands on top of something else: without room it gets another track.
- **Select.** Click, Shift-click, or draw a box around things. Drag one of them to move all. Cmd+G keeps them together from then on, and Shift+Cmd+G lets them go. D selects the clip under the playhead.
- **Copy.** Cmd+C and Cmd+V copy whatever is selected to the playhead, with the distances between them. Shift+Cmd+V pastes only the look: color, crop, volume, fades and animations, or the style of a title.
- **Clip tools.** Freeze holds the picture at the playhead. Reverse, Steady and the curves under Speed make a new file next to yours, which stays as it is. Speed goes from a quarter to four times, and what lies over the clip keeps its place on it. Rotate turns the picture to the right, for a video filmed on its side.
- **Fades and volume.** Drag the dots at the top of a clip to fade its sound in or out. On a selected sound, drag the line up or down for its volume.
- **Transitions.** Point at a cut and press the plus, or drop a transition on it. Drag the mark to make it longer. Click it to change it with the cards at the left, put it on every cut or take it off.
- **Beats.** Music shows its beats as dots, the first of each bar larger. Clips snap to them once you zoom in far enough to tell them apart.
- **Markers.** Shift+M sets one at the playhead and takes it away again. Clips snap to markers.
- Right-click anything for what can be done with it. The magnet (N) turns snapping on or off, and holding Shift turns it off while you drag. Escape forgets a drag you have not let go of.

In **Media > Files**, search filenames or Higgsfield prompts. Drag a file onto a track or press its plus. You can also drop files from your computer onto the window. A sound shorter than a second reads "under 1 s".

Moved or renamed a recording? Studio names the missing file and offers **Look in** for a folder. `veecut relink` (or `--in DIR`) does the same from the terminal, `veecut status` marks the file MISSING, and agents have a `relink` MCP tool. VeeCut matches by file name, refuses a different kind of file or a shorter one, asks when two files fit, and Undo takes it back.

## Captions

An edit you made by hand has no captions at first. Open **Captions** and press **Add captions**. VeeCut listens to the recordings in the edit and writes what is said, timed to the words. You can go on editing meanwhile, and one Undo takes the captions back. `veecut captions --rebuild` does the same from the terminal.

- **Styles** shows your own words in six looks: Big yellow, Clean, Karaoke, Bold pop, Subtitle and Minimal. One click changes all captions. **Adjust** has the font, size, colors and place.
- **Words** is everything that is said, as text. Click a word to go there, or drag over some and press **Cut** (or Delete): they leave the picture, the sound and the captions together. **Fix** puts the right spelling in every caption and title at once. The small times between words are pauses. Click one to cut it, or **Cut pauses** for all of them. The search finds words, or what comes closest.
- **Lines** is the captions one below the other. Click one to type in it. Enter splits it at the cursor, Backspace at its start joins it to the one before, and the plus adds a caption at the playhead. With some styles you can mark a word so that it always has the color.
- The three dots have **Translate**, **Import subtitles**, **Save as .srt** or **.vtt**, **Listen again** and **Remove captions**.
- Captions have one size through the whole video. Only a word that is wider than the picture makes its own caption smaller.
- Captions keep off faces, titles, stickers and corner pictures, and in a tutorial off what is written on the screen. While a title shows they stay at one height.
- Captions and titles have an outline, so they read on any picture without a box. Text without one gets an outline where the footage would make it hard to read. Your colors are never changed.

A clip you drag to another place takes its captions, titles, overlays and sounds along. After duplicating a spoken clip, open the three dots in **Captions** and choose **Listen again**. Compare the current pages with the proposed words and times. When a page starts and ends at the same time in both lists, **Keep** preserves its current words, word timing and emphasis. **Keep all matching** does this for every such page. **Rebuild captions** replaces the rest of the first caption track, including manual edits. **Cancel** leaves everything alone. Undo restores the previous pages.

**Translate** writes a request for your AI agent in the prompt box: into which language, and whether it goes under your captions as a smaller second line or takes their place. Read it, then send it.

**Import subtitles** reads `.srt` and `.vtt` files, also from other programs. You can drop one on the window, too. An edit that has captions asks whether to replace them or to add the file as the second line. Captions you saved and import again come back as they were, with the time of every word. `veecut captions --import FILE` does the same from the terminal, with `--second` for the second line.

`veecut captions --rebuild -p SLUG` rebuilds the first caption track without a review and says how many pages were added, removed, retimed or reworded. Add `--keep-matching` to keep the current words wherever a page still starts and ends at the same time. Use `veecut undo -p SLUG` to restore the previous pages.

## Music and sounds

The **Audio** tab has four parts. Click anything to hear it; its plus adds it. One Undo takes it away again.

- **Music** has your own songs, five that VeeCut makes itself (Calm, Gentle, Upbeat, Arcade and Night forest), and a search for free music on the web. **Chill**, **Happy**, **Epic**, **Lofi** and **Sad** under the search field each start one. Songs you put in `my-sounds/music` are there in every project. Music plays under the whole edit, repeats when it is short, ends with it, and gets quieter while someone speaks. **Cut to the beat** moves your cuts onto the nearest beats. With nothing selected, **Sound** at the right has **Clean voice** and how much the music goes down under speech.
- **Sounds** has the [sound kit](recipes.md#the-sound-kit). Type to search it, and press **Find online** for free sounds from the web. The plus puts a sound at the playhead.
- **AI voice** reads what you type or paste, in English, Filipino, Taglish and seven more languages. Each voice says hello before you choose it, without a download. The first time you use one, VeeCut says how large the download is (68 MB for the English voices, 2.0 GB for the others) and asks. After that they work without internet. With **Captions** on, your own words come along as captions. Sentences that did not come out clearly are named, so you can listen to them. **Add my voice** makes a voice of your own from twenty seconds of you reading aloud. It stays on your computer. With [Higgsfield](generate.md) connected, its voices are in the same list for credits.
- **Record** counts to three, then records your microphone while the picture plays. You see how loud you are before it starts. Space or **Stop** ends it, and you hear the take over the picture. **Keep** puts it on the timeline, **Again** starts over. Takes you do not keep stay in the list, also after VeeCut was closed in the middle of one. Turn **Hear the video** on only with headphones.

Songs and sounds from the web show one word about their licence: Free, Credit (VeeCut keeps the line for your description) or Check. Point at one for the whole licence.

## Text

Each card in **Text** shows its style and moves when you point at it. Click one and it goes in at the playhead, clear of the face, ready for you to type. Click another right after to change your mind; the plus adds a second one. You can also drag a card onto the timeline or the picture.

**Titles**, **Animated** and **Social** are ready-made, **Basic** has plain words, name tags, lists and a counter. Marker wipes a highlighter band in behind its words. Meter is a twelve-segment bar that fills over the item's length, so one that spans the video shows story progress. To keep a look you made, select the text, open **Mine** and press **Save this style**. It is there in every project.

## Effects, transitions and stickers

- **Effects** go on the whole picture for three seconds from the playhead, or on the clip, text or sticker you selected. A lit card is on; click it again to take it off.
- **Transitions** go on the cut nearest to the playhead, or on the one you clicked in the timeline, and play once so you can see them. **Length** sets how long, **On every cut** copies it to all of them, and **None** takes it off. You can also drag one onto a cut.
- **Stickers** land beside the face with a small pop. Search in English or Tagalog (`puso`, `apoy`, `pera`). With one selected, choose **Pulse**, **Float** or **Wiggle**. The words of labels and the colours of arrows and ticks can be changed at the right. **Mine** keeps pictures of your own, such as a logo.

VeeCut only knows where the face is after a first cut looked at the recording.

## Edit on the picture

Click something on the picture to select it. Drag it to move it, a corner to size it, the round handle to turn it, and a side to make a framed clip or a shape wider or taller. It goes on the middle and the edges when it is near them, and Shift keeps it on one line. The footage behind everything moves once it is selected. Captions move and grow together.

Double-click a title or a caption to type over it. Cmd/Ctrl+Enter or a click elsewhere keeps the words, Escape puts the old ones back. With Option/Alt, the arrow keys move what is selected by one pixel of the video, with Shift by ten.

## Clips

- **Video** has the size and place, and **Fill** or **Whole**: whole leaves room for the **Canvas**, which is the footage blurred, a color, a gradient or a picture. **Crop** shows the whole footage with handles for the part you keep. You can mirror it, round the corners of a framed clip, or cut it out as a circle, a heart and so on with **Mask**.
- **Background** is what is behind a person: **As filmed**, **Blur**, or **Remove**, which lets the **Canvas** or the track under it show. It works on any clip or picture, and **Apply to all clips** does the whole video. The first use downloads a 26 MB model. A minute of video takes about a minute and a half, and VeeCut says how long is left; you can go on editing or stop it. Changing the amount afterwards takes no time. **Words behind them** puts huge words between a person and the background, see [Cut-out and the mega word](recipes.md#cut-out-and-the-mega-word). For a **Green screen**, click its color on the footage.
- **Speed** changes how long the clip is. **Curve** starts or ends fast, or slows down in the middle, and **Reverse** plays it backwards. The sound keeps its pitch.
- **Audio** has the volume, fades, **Clean voice** and voice effects. A clip over the main track is silent until you turn on **Play its sound**.
- **Motion** has moves in, out and on a loop; the picture plays the one you choose. **Camera** pushes in, pulls back, pans or tilts over the whole clip, and **Zoom in here** starts a zoom at the playhead. **Transition** sets how the clip begins, and **On every cut** gives all cuts the same. On overlay tracks it is called **Entrance**.
- **Keyframes** make a move of your own: press the diamond, go to another moment and change the size or place.
- **Color** has filters, **Color file** for a `.cube` file of your own, adjustments, and a **Mood** such as halftone. **Apply to all clips** gives them to the whole track. **Looks > Adjust** has the colour of the whole video.

Shapes have no moves in and out of their own yet; use keyframes for them.

**Settings > Styles** has every style you have and finds more. Paste a link there or drop a folder or `.zip` on it. Skills that only your AI agent uses are at the end of **Settings > Connections**. For all of it, read [Styles and skills](styles.md).

## Footage, rights and generated media

**Media > Footage** searches the free footage providers and shows thumbnails. Filter by All, Videos or Pictures. The list of sources is folded. Pexels stays off until you connect it: open **Sources**, press **Connect Pexels** and paste a free key from pexels.com/api. VeeCut checks the key with Pexels and saves it in the workspace `.env` (or set `PEXELS_API_KEY` yourself).

Each result shows its licence, author, length and why it is flagged, if it is. **Add to files** downloads it into the project. **Add at playhead** also places it on the B-roll track (2 s for a picture, up to 3 s for a video). Downloads run in the background and can be undone. If one source does not answer, the panel says so in plain words and still shows the other results. If none answers, it asks you to check your internet connection.

**Media > Rights** lists every found file with its provider, licence, author and a button to open its page. **Approve rights** clears a flag. **Flag for review** adds one with your reason. Credit lines for the video description sit below, with **Copy credits**. The rules are in [Found footage and rights](recipes.md#found-footage-and-rights).

**Media > Generate** makes pictures and video with your Higgsfield account, if you connect it. **Make a song** and **Make a sound** at the end of the Audio lists do the same for what you hear. See [Higgsfield](generate.md).

## Saving and earlier versions

Studio saves as you work, and every way of closing it saves your last edit, also words you are still typing. It asks before it stops anything that is running: an export, a first cut, Add captions, a recording, a request, a download or an agent.

**Earlier versions** is in the menu of the project's name. VeeCut keeps the project's last 50 saves, yours and your agent's. Each shows the picture at your playhead as it was then, its age and what changed since. **Go back to this** is one step that Undo takes back.

## Say what should change

The box under the picture takes plain words, in English or Taglish: "cut the pauses and add captions", "gawing mas malaki ang captions". Cmd+K opens it, Enter sends, Shift+Enter starts a new line.

- **Free, on this computer.** VeeCut does the common edits itself, at once, without an agent and without sending anything anywhere. The buttons in the box are the best next steps for this edit, or for the clip, title, sticker or effect you selected, and `/` shows all of them. The box also does what the buttons do: "undo", "split the clip here", "export the video". "Add a sticker" opens the stickers, and "make it better" gets you three things to try. When a word you name is said twice, it asks which one you mean. Right-click one you never want for **Don't suggest this**. Captions need a speech model once; the box names its size and waits for your yes.
- **With an agent.** Everything else goes to the coding agent you connected. None is connected at first, and the box says so only when a request needs one. [Work with a coding agent](agents.md) explains how to connect one, what it gets and what it may do. The name at the lower right says who takes the words you typed, with the agent's model, effort and backup behind it.
- **What it is about.** A request is about what is selected when you start typing. The crosses take that off. Type `@` for this moment, a clip, a caption, a text or a file by its name, or press the hand (P) and circle a spot, click a clip or drag along the times. Each gets a number in your words, such as "clip 1", and the same number on the timeline. A picture of a circled spot stays on your computer unless you share it.
- **Speak it.** The microphone writes down what you say, on your computer, for you to read before you send it.
- **While it works** the row over the box says what is going on, with **Stop**. You can go on editing, and send the next request: it waits its turn.
- **Afterwards** the row says what changed, read from the edit itself: "14 pauses cut, 21 seconds shorter". The times jump there. **Compare** shows both edits at the same moment of your footage, one change after the other.
- **Undo** takes a whole request back in one step and puts your words back in the box, so you can say it differently. If you edited since, it asks first and says how many of those edits would go too. Cmd+Z does the same.
- The clock has your earlier requests: what each changed, **Go back** to before it, and **Use again**.

When a request, an agent or another program changes the open project, the timeline shows what it did: a green bar on each changed item and a green tick, with the seconds, where time was cut. The marks go away with your next request or edit.

## Export

Press **Export** (Cmd+E), pick where the video goes, and press **Export** again.

- **TikTok, Reels**, **YouTube**, **Feed** and **Square** show your own video in that shape. An edit with a size of its own has a card for that too. Only the exported copy changes, in the same way as from the menu of ratios: a screen recording stays whole, and captions and faces keep their place.
- **Best quality** is the default. **Quick draft** is faster and softer, for checking the edit. **Sharp 4K** makes a larger file and takes longest; text gets sharper, and so does footage that was filmed in 4K.
- The length and about how large the file will be stand at the bottom.
- **Captions file** saves the captions as `.srt` or `.vtt`, for YouTube's own captions. **Cover picture** saves the moment you see as a `.jpg`. Drag below the picture to choose it. Both get the video's name. Turn **Video** off to save only them.
- **Sound only** saves the sound as `.mp3`, `.m4a` or `.wav` instead of the video, for a podcast. It sounds exactly like the video.
- What is left to check is listed with a button that goes there. When a new shape cuts off a lot of the picture, **Show all of it** repairs that on the spot. **Back to export** or Esc brings the form back as it was. A video with a missing file waits until you find it.
- If found footage is flagged and nobody approved it, Best quality lists it and waits until you allow each one or stop using it. Quick draft still works.

While it works you see the picture it is on and about how long it still takes. **Keep editing** closes the window and the export goes on. **Stop** can take a moment, and leaves earlier videos untouched.

Then the finished video is there, with **Play**, **Show in folder** and **Copy**, which copies the file itself so you can paste it in a chat. VeeCut also checks the file: whether it has sound, how loud it is, and whether the picture goes black. If you used generated clips or footage that asks for credit, it reminds you, and copies the credits for your description. The result stays until you change the edit.

**More** (the three dots) has:

- **Only a part**: a test of a few seconds. Drag the ends of the bar, or press I and O to mark the frame you see. **Export part** writes a separate `-section.mp4` to `outbox/` in the same shape and quality and leaves the name of the full video alone. **Ask** opens the prompt box on that part instead. The agent gets the times and preview size, not a picture or video.
- **Earlier exports**: this project's videos in `outbox/`, also those an agent made, with a picture, their length and size. **Refresh** picks up new files. The list goes by file names, so videos saved under other names or elsewhere are not in it.
- **Resolve or Final Cut**: see below.

## Go on in DaVinci Resolve or Final Cut Pro

**Export > More > Resolve or Final Cut** saves an FCPXML file with the cuts, layers and sound, and your captions as an SRT file beside it. `veecut handoff` does the same from the terminal and writes to `outbox/`.

Not everything goes along. Titles, shapes, zooms, crops, transitions, animations, colour, effects, fades, cut-outs, backdrops, voice changes and the music getting quieter under speech stay behind. VeeCut tells you which of them your edit has.

We checked the file against Apple's format rules and with OpenTimelineIO, and every clip was within one frame of its place. We have not opened it in either editor yet. If something looks wrong there, please [tell us](https://github.com/Demonbane18/veecut-studio/issues/new/choose).

## When something goes wrong

An error stays over the picture until you close it. If VeeCut crashes, it writes a log to `~/.veecut/logs` and mentions it once at the next start. It keeps the newest five logs of each kind.

**Report a problem** in the help menu copies the details and opens [the page for them](https://github.com/Demonbane18/veecut-studio/issues/new/choose). You get the versions, your system, where ffmpeg is, the names of connected agents, the last error and the last crash log. Your home folder is shortened to `~`, and there are no keys, notes or project content in it. VeeCut sends nothing by itself; paste the text into the report.

## Keyboard shortcuts

Cmd on macOS, Ctrl elsewhere. Press ? for this list in the editor, and type to search it by name or by key.

| Keys | Action |
| --- | --- |
| Space or K | Play or pause |
| J / L | Back / forward 1 second |
| Shift+J / Shift+L | Back / forward 5 seconds |
| Left / Right | Back / forward 1 frame |
| Shift+Left / Shift+Right | Back / forward 5 frames |
| Up / Down | Previous / next cut |
| Home or Enter / End | Go to the start / end |
| S or Cmd+B | Split the clip at the playhead |
| Q / W | Cut off the clip before / after the playhead |
| Delete or Backspace | Delete the selection |
| D | Select the clip under the playhead |
| Cmd+C / Cmd+X / Cmd+V | Copy / cut / paste at the playhead |
| Shift+Cmd+V | Paste only the look |
| Cmd+G / Shift+Cmd+G | Group / ungroup |
| Cmd+R | Speed |
| Shift+M | Marker at the playhead, or take it away |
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
| Cmd+1 to Cmd+8 | Open Media, Audio, Text, Captions, Effects, Transitions, Looks or Stickers |
| Cmd+F | Search styles in Looks, otherwise find media by filename or generation prompt. Esc clears the search. |
| Cmd+Shift+F | Find spoken words. Enter steps forward, Shift+Enter back. Esc clears the search. |
| M | Ask about this moment |
| P | Point at what to change: circle a spot, click a clip or drag along the times |
| Cmd+K / Enter | Type what should change / send it |
| Tab | Take the grey words in the box |
| / | Everything VeeCut can do itself |
| Cmd+. | Stop what is running |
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
| `VEECUT_STUDIO_TAB=media\|audio\|text\|captions\|effects\|transitions\|looks\|stickers` | Opens that tab of the left card, by the word under its icon |
| `VEECUT_STUDIO_TAB=footage\|sources\|generate` | Opens a part of Media; `sources` is Rights |
| `VEECUT_STUDIO_TAB=music\|sounds\|voice\|record`, `words\|lines`, `filters\|styles\|mixes\|lut\|look` | Opens a part of Audio, Captions or Looks; `look` is Adjust |
| `VEECUT_STUDIO_TAB=ask\|guide\|preview` | Opens the prompt box, First steps or full screen |
| `VEECUT_STUDIO_QUERY=<words>` | Searches `media`, `words`, `sounds`, `styles` or `mixes`, runs the `footage` search (default `moon`) or the one for `music`, or fills the text of `voice`, the prompt of `generate` or `ask`, or the box of the first screen. Captures wait for thumbnails. |
| `VEECUT_STUDIO_FOUND=<file>` | Takes this saved answer (`veecut find --json`) for the search in `music` or `sounds`, without the network |
| `VEECUT_STUDIO_MIC=<16-bit WAV>` | Stands in for the microphone in `record` and My voice. Captures and tests never open a real one. |
| `VEECUT_STUDIO_SELECT=<item id>` | Selects that item, so the right card shows it. Several ids go between commas. |
| `VEECUT_STUDIO_AT=<seconds>` | Moves the playhead there |
| `VEECUT_STUDIO_CLICK=<name>\|<name>` | Presses these controls one after another, by the names a screen reader says, such as `Help\|Shortcuts`. Where two have the same name, give the place in the window instead, such as `306,595`. |
| `VEECUT_STUDIO_HOVER=<name>` | Then rests the pointer on this one |
| `VEECUT_STUDIO_RIGHT=<x>,<y>` | Then right-clicks at this point of the window |
| `VEECUT_STUDIO_DRAG=<x>,<y>><x>,<y>` | Then presses at the first point and is held at the last. More points in between are passed on the way. |
| `VEECUT_STUDIO_DRAG=<card>\|<seconds>` | Then holds this card over the main track there, or over the picture with `<card>\|picture` |
| `VEECUT_STUDIO_SIZE=960x640` | Sets the window size in points (minimum 960x640) |
| `VEECUT_STUDIO_SAFE_AREA=1` | Shows the safe area in the viewer and export preview |
| `VEECUT_STUDIO_PICTURE=drag\|point\|type` | Holds the selected item halfway through a drag on the picture, turns Point on, or types in the selected title or caption |
| `VEECUT_STUDIO_PART=captions` | With `styles`, compares one part across installed styles. Accepts any section name and an optional query. |
| `VEECUT_STUDIO_HIGGSFIELD=connection\|quote\|finished` | With `generate` and Higgsfield connected: its readiness, a price check, or an existing job. It never creates a job or signs in. |
| `VEECUT_STUDIO_NEW_KIND=auto\|explainer` | Without a project, captures the first screen, with no kind chosen or with that one |
| `VEECUT_STUDIO_DIALOG=connections` | Opens Connections, over a project or, with `VEECUT_STUDIO_NEW_KIND`, the first screen. `VEECUT_STUDIO_CONNECT=claude` (or another agent, `higgsfield`, `pexels`, `groq`) opens the terms on that card. Nothing is connected. |
| `VEECUT_STUDIO_DIALOG=versions\|shortcuts\|quit` | Opens that window; `quit` is the question before closing on a running export |
| `VEECUT_STUDIO_DIALOG=rebuild` | Reviews caption pages without applying them |
| `VEECUT_STUDIO_DIALOG=compare` | Shows the newest request with saved before and after edits |
| `VEECUT_STUDIO_DIALOG=review\|failed` | Shows the draft or request review reached from Export |
| `VEECUT_STUDIO_DIALOG=mix` | Opens Save this style without saving anything |
| `VEECUT_STUDIO_DIALOG=export` | Opens Export. `VEECUT_STUDIO_CLICK=Export` then starts it, `VEECUT_STUDIO_HOVER=Stop` waits for the first picture and `VEECUT_STUDIO_HOVER=Copy` for a short video to finish. Set `VEECUT_STUDIO_EXPORT_ASPECT` to `9:16`, `16:9`, `4:5` or `1:1` to preview a preset. |
| `VEECUT_STUDIO_DIALOG=section\|section-note` | Shows Only a part around `VEECUT_STUDIO_AT` without writing a video, or an unsent request about it |
| `VEECUT_STUDIO_DIALOG=exports` | Shows this project's earlier videos without opening a player |
| `VEECUT_STUDIO_DIALOG=handoff` | Saves `outbox/handoff.fcpxml` for another editor and shows what it says |
| `VEECUT_STUDIO_DIALOG=kit\|kit-open\|kit-dialog` | Shows every part of the interface: at rest, with a menu and a popover open, or behind a dialog |
| `VEECUT_STUDIO_SKILLS=1` | Opens the Styles window |
| `VEECUT_STUDIO_ERROR=<message>` | Shows an error |
| `VEECUT_STUDIO_RELINK=<folder>` | Looks for missing media in that folder first |
| `VEECUT_STUDIO_DROP=<path>` | Hovers these files (several separated like `PATH`) over `VEECUT_STUDIO_DROP_ZONE=timeline\|picture\|files\|window` and saves `00-hover.png`, then drops them there and saves `01-dropped.png` |

</details>

To check the whole first edit in one go, run `VEECUT_STUDIO_FLOW=<empty directory> veecut studio` in a fresh workspace. The editor makes the sample clip and its first cut, plays three seconds without sound, tries and applies just the Arcade captions, exports at the default quality, checks the file, closes the dialog and finds the video again. It saves a screenshot of each step and exits with an error if a step fails. It needs no network, speech model or agent account. Set `VEECUT_STUDIO_GIVE=<paths>` (separated like `PATH`) or `VEECUT_STUDIO_QUERY=<words>` to put your own files or words in the box instead; the walk then ends when the draft is open.
