# Changelog

What changed in VeeCut Studio, newest first, in the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## Unreleased

### Added

- `veecut agent` says at the end which model answered and how many changes there were, and `veecut undo --times 3` takes them back at once.
- Clips about something: `veecut edit talk.mp4 --kind clips --about "navigation, descent"` makes clips only of moments in which one of these words is said. Agents have the same as `about`.
- Search a whole recording from a clip of it: `veecut transcript-search "words" --source`, and `veecut transcript --source`. When a clip does not say something, the search tells you where the recording does.
- VeeCut has a logo: one long take on the left, the same take cut into clips on the right. The Dock and the taskbar show it while VeeCut runs.
- A timeline that works like the one on your phone. Drag clips into another order and their captions, titles and sounds go along, lift a clip up to lay it over the video, draw a box around things, group them, copy them with their distances, or paste only a look.
- Freeze, reverse, speed with five curves, mirror, stabilize, markers and a quarter turn for footage filmed on its side in one row of tools, and the same words in every right-click menu.
- Fades and volume are dragged on the clip itself, a cut takes a transition with one click, and music shows its beats to cut on.
- What you add scrolls into view on the timeline, also when you click it on the picture.
- **Replace** in the menu of a clip puts another file in its place. The clip keeps its length, its place and its look.
- Lock a track to leave it alone. Tracks come and go by themselves with what is on them.
- Fourteen transitions: fade to white, blur, slide in four directions, wipe, circle, split, zoom in and out, spin, shake and light leak. The cut lands in the middle of the move, with the sound.
- Smooth skin: fewer blotches, pimples and shine, with pores, eyes and hair left as they are, in any light and on every skin color. Ask with `veecut do "smooth my skin"` or "pakinisin ang balat ko", or pick it in Effects.
- Fourteen effects: VHS, fisheye, mirror, zoom blur, light leak, dust, duotone, halftone, bars, pulse, neon, mosaic, vignette and sharpen.
- `veecut list transitions`, or `effects`, `filters`, `animations`, `shapes` or `fonts`, prints the names an edit can use with a line about each. Agents get the same over MCP.
- One box to start from: "What are you making?". Drop in a recording, a folder of clips with a song, or pictures, paste a script, or type what you want in English, Filipino or Taglish. VeeCut works out the kind of video, asks for what is missing and makes the first cut.
- Paste a script on the first screen and get a finished faceless video: a voice on your computer reads it, with captions and, if you like, free pictures. VeeCut asks before it downloads the voice.
- A faceless video without pictures stands on a background that moves gently all the time, in colors that suit what it is about.
- **Find pictures**, or `veecut do "hanapan ng pictures"`, looks for free pictures of what a script is about and of the things it names, in English or Taglish. Each one shows only while its thing is talked about, and what is not sure to fit is left out.
- **Another voice** has a script read again by somebody else, and **Say it differently** changes what the voice says. Captions, pictures and titles stay on their words.
- Hear who reads your script and choose another voice right on the first screen.
- **Recent recordings** on the first screen shows the newest files of your workspace with a picture and their length.
- An empty project shows where to drop your videos. Several at once lie on the timeline one after another.
- Search, duplicate, rename and delete projects on the first screen. Deleted projects go to the Trash.
- Looks shows every filter on your own picture, with a strength slider, for the whole video or one clip. Import your own `.cube` color file from the same tab.
- Run the pointer across a video in Media to look through it. A file's menu renames, shows, replaces or deletes it, and a missing one has Find on its card.
- Import a whole folder, and sort or filter the files by kind, name or length.
- Type or paste words in **Audio > AI voice** and a voice reads them on your timeline, with captions in your own words. Hear each voice first, without a download, or make one from twenty seconds of your own reading.
- Record a voice-over in the editor while the picture plays: a count-in, how loud you are, then keep it or say it again. A take is never lost, also when VeeCut closes in the middle of it.
- Search free music and sounds in the Audio tab, hear them before you add them, and move your cuts onto the beat of a song with one button.
- Edit by the words in **Captions > Words**: cut what you select, take out the pauses one by one or all at once, and fix a word everywhere.
- Thirteen caption looks as moving cards with your own words in them, from big and loud to handwritten, and a card that brings your own settings back. A larger look keeps off the face. **Captions > Lines** lets you type over, split and join captions.
- Import captions from `.srt` and `.vtt` files, also by dropping one on the window or with `veecut captions --import FILE`. A second language can go under the first as a smaller line (`--second`), and **Translate** asks your AI agent for one.
- **Save: Sound** in Export saves an `.mp3`, `.m4a` or `.wav` in place of the video.

- Change a clip's speed and its length follows: `set_speed` in `veecut ops` and over MCP keeps the part of the video you chose, moves everything after it, and keeps captions, text and sounds on the picture they belong to.
- Crop a clip to part of its picture, or mirror it left and right or upside down. Captions keep clear of faces after both.
- Twenty filters, your own `.cube` color files, and per-clip color: brightness, contrast, saturation, warmth, tint, highlights, shadows, sharpen and fade.
- Green screen: pick the color to remove, even from an unevenly lit screen, with soft edges and its glow taken off the subject.
- Cut a clip to a circle, rectangle, band, half, heart or star, soft-edged, turned or inside out.
- Twelve more blend modes, and arrow, star, triangle, heart and speech bubble shapes.
- Move, scale, turn and add effects to clips on the main track, and pick what shows behind them: the picture blurred, an image or a gradient, also in place of black bars.
- Animate clips, pictures and stickers in, out and on a loop; text gets the same loops, a length for its animation, and zoom, spin, blur, bounce and flip.
- Edit on the picture: drag to move, corners to size, a handle to turn, sides to widen, with lines to line things up, and double-click to type. The words are typed under the picture, so nothing covers it. Option or Alt with the arrow keys moves by a pixel.
- The settings of a clip are in tabs, Video, Speed, Audio, Motion and Color, with small moving pictures in place of lists of names, on your own footage.
- Crop with handles on the whole footage, and pick the color of a green screen by clicking it.
- Cut a person out of any clip or picture, and see how long it still takes.
- Select several clips and change them together, or give one clip's color, sound or moves to all.
- Say where captions stand: **Upper**, **Middle** or **Lower**, or **Auto**, which keeps them off faces and titles. Where you put or drag them, they stay.
- Pick a background with nothing selected and every clip shows it. **None** fills the video again.
- The font list shows every font in its own letters.

- Blur or take away the background behind a person, for the whole video or any part, over cuts: `veecut do "blur the background"`, or put a picture or a color behind you with `remove_background`. It says how long it takes before it starts, and another strength is instant.
- Type words and get a voice-over: `veecut say "…"` puts it on the timeline, with captions in exactly your words. English and Filipino voices run on your computer, free and offline after one download that VeeCut asks about first. `veecut voices` lists them, and you can add your own voice.
- Turn a script into a finished explainer or documentary without recording anything: `veecut edit --script script.txt --voice Ximena --broll …`.
- Stickers: 157 pictures, arrows, ticks and labels like "Wait for it", and pictures of your own. Search in English or Tagalog, click one, and it lands beside the face with a small pop. It can pulse, float or wiggle. `veecut sticker fire --at 5` and "add a fire sticker at 5 seconds" do the same.
- Tabs for text styles, effects, transitions and stickers, with cards that move when you point at them, on your own clip where that helps. A click adds one at the playhead, or drag it onto the timeline or the picture. Every step is one Undo.
- Put a transition on one cut or on every cut, and set how long it takes.
- A vlog or a promo needs no song: VeeCut makes the music and cuts to its beat. The tile with the note on the first screen changes it: Calm, Gentle, Upbeat, Arcade, Night forest, or a song of yours. "Vlog na may chill music" chooses Calm. The same from the terminal and over MCP, with `--music calm`.
- **Chill**, **Happy**, **Epic**, **Lofi** and **Sad** in Audio search the free music with one press.
- Keep a text style of your own: select a text, open **Text > Mine** and press **Save this style**.
- Shapes come in, leave and loop like text and clips, and there is a check mark.
- Change the camera of a podcast in plain words: "show the other camera here", "use camera 2 from 1:20 to 2:00", "switch cameras every 10 seconds", "show whoever speaks" or "ipakita yung kabilang camera". The pictures stay in time with the sound.

- A video laid over the main one can be heard: set `heard` on it, for reactions and picture in picture. It keeps its volume, fades and speed, and a voice in it turns the music down.
- Clean up the voice in one clip, from a little to completely: `clean` takes hiss, hum and traffic away and evens out the words. It is worked out once for a recording, so playback starts right after a change.
- Record a voice-over from your microphone with `veecut record`. It counts to three, shows how loud you are and puts the take on the voice track. The recording stays on your computer.
- Save only the sound of an edit: `veecut render --audio talk.mp3`, or `.m4a` or `.wav`. It sounds exactly like the video.
- Calm music that VeeCut plays itself, free to use anywhere: `veecut music pads`, `plucks` or `beat`. It is made for the length of your edit and ends with it.
- Search free music and sound effects: `veecut find "calm piano" --music` and `--sounds` show only what a published video may use, and keep the credit line.
- Twenty-three more simple edits in plain words, free and without an agent, in the box under the picture, `veecut do` and MCP: add a voice-over, clean or change a voice, volume, mute, put a clip's sound on its own track, save only the sound, freeze, reverse, speed ramp, steady a shaky shot, keep a face in the middle, cut to the beat, mark the beat, transitions, filters, colors, effects, mirror, crop, a picture in a corner, two videos side by side, and fill the empty sides. "Pabagalin mo yung gitna tapos gawing black and white" is one request and one undo.
- The next request can change or take off what is in the edit: "remove the title", "change the title to What GOLD can see", "make the title bigger", "move the captions up", "no zooms", "remove the sound effects".
- Cut out or keep a part by its times: "cut from 0:05 to 0:08", "delete the first 3 seconds", "keep only the first minute", or "delete this clip". Speed the whole video up or slow it down: "make it 1.2x faster".
- Zoom in at one moment: "zoom in when I say long pauses" or "zoom in on my face at 0:05".
- When VeeCut can't do exactly what you typed, the box offers the closest edits as buttons, and they come first in the list while you type. `veecut do` and MCP answer with words that work, such as `veecut do "cut 0:09 to 0:19"`.
- The box does what the buttons do: "undo", "split the clip here", "duplicate this clip", "play", "export the video", also at the end of a request: "cut the pauses and export it". "Add a sticker", "add a filter" or "change the caption style" opens the place to pick one. "Remove the caption box" takes the dark box off.
- "Make it more engaging" or "gandahan mo pa" gets three things to try, one press each.
- When the words you name are said more than once, the box asks which one, with their times and **Both**.
- Suggestions fit the kind of video: blend the shots of a vlog, cut them to the beat, blur empty sides, clean a voice when there is noise behind it, save a podcast's sound.
- Voices, songs and sounds from Higgsfield, for credits of your own account and with the price first. Its voices are in **Audio > AI voice** and on the first screen, **Make a song** and **Make a sound** at the end of the Audio lists. In a terminal they are `veecut say "…" --voice higgsfield:NAME`, `veecut generate song` and `veecut generate sound`. Typing "gawa ka ng kanta tungkol sa pusa ko" opens the form and spends nothing, and the same words in the same voice are paid once.
- Nine voices for a clip: deep, high, robot, phone, megaphone, radio, echo, cave and underwater. The words stay on the picture.
- "Make the cuts faster" cuts a vlog, a promo or a music video twice as often, on the beat, with footage it has not shown yet.
- Say it the way you talk: "when she says dramatic, zoom in", "cut the last sentence", "putulin mo sa 45 seconds", "mas chill na music", "add follow for more tips at the end".
- `veecut do "make the background blue"` colors the moving background of a faceless video, "stop the background from moving" holds it still.

### Changed

- Messages stand between the tools over the timeline and no longer on your picture, one at a time. Good news such as "This shot is steady already" is not red.
- With something selected, the box suggests what goes with it: a blurred background, smoother skin or another speed for a clip, **Bigger** and **Make it wiggle** for a title or a sticker, **Stronger** and **Softer** for an effect. `veecut do resize`, `keep_moving` and `effect_strength` do the same.
- The main video stays in sight on the timeline however many rows lie over it.
- A new title starts over the head of somebody who talks, not on the chin.
- **Compare** says what a clip got: a blurred background, an effect by its name, smoother skin.
- VeeCut sees faces from the side as well as from the front, and finds them ten times faster. It looks for them while it listens, so a first cut of a long talk is ready sooner.
- Captions stay where they are when you add a title, a name tag or a sticker. New things take a free place instead, clear of the face, the captions and each other, and a title gets a little smaller before it covers anything. Captions still make room for a text you put on them yourself.
- Name tags, end cards, the headings of an explainer and "8× SPEED" come without a dark box, and so do the captions of a tutorial. The ones with a box are cards in **Text**. Edits you already have look as before.
- An agent uses only free voices until you set `agents_may_pay = true` under `[voices]` in `config.toml`, and one that VeeCut starts cannot download a voice for you. Studio says "may cost" beside a Gemini or ElevenLabs voice, and where your script goes.
- `veecut record` works only in a terminal, so no agent can open your microphone.
- **Skills** is now **Styles**, a window of pictures: paste a link or drop a folder or `.zip`, see each style on your own edit with a plain line about it, apply it, and search what others made. It warns about a missing licence and asks before it adds something that is not marked safe. The skills only your AI agent uses are in Connections.
- **Save this style** keeps the captions, colors and other parts this edit changed, under any name you type.
- Media > Generate asks for the price first and then says it on the button that spends it. Choose the shape, start from a picture by dropping it on the form, and see what you made before as pictures.
- A project that uses anything new since 0.3.1 is saved in project format 5. Older versions say it needs a newer VeeCut instead of dropping parts of it. Other projects are saved exactly as before.

- What VeeCut asks you to check is written in plain words with the time it is about, for example "The caption at 0:14 is hidden". Commands stand beside it on the command line only, and in `review_help` with `--json`.
- What is left to check has a button that does it, such as **Show all of it**, and goes away by itself once it is done. A missing opening title is a suggestion in the prompt box and no longer something to check.
- An export is named after your project: "My trip.mp4", then "My trip 2.mp4".
- Connections says what an AI agent is good for and begins with the one that is free without an account.
- One name for one thing: **Ratio** is the format of the video, **Mask** cuts a clip out in a shape, and a shape is a star or an arrow. Punch-ins are **Zooms**, Backwards is **Reverse**, Treatment is **Mood**, a `.cube` file is a **Color file**, and Claude Code is **Claude**.
- **Text** opens on its colorful titles. With a caption selected, its looks stand once on the screen, larger. Words behind a person have **Auto size**.
- The sample recording says **Make a first cut**, the name of the button.

- The box says no only after you send, never while you type. The buttons that help come first, and words VeeCut could not do stay in the box.
- **Styles** opens on your styles. A link or a file to add is under **Find more**.
- "Cost not reported" is gone from the steps of an agent, and "Free, on this computer" from every result.

### Fixed

- An agent works on the project you asked about, also when it forgets to name it. A name that fits no project is answered with those that do.
- Claude Code finishes a long first cut instead of answering that it is still running, and Stop also ends the shells it left waiting.
- A first cut that is stopped, or whose window is closed, leaves no empty project behind.
- `veecut ops` refuses a title or clip that starts after the end of the video, names the fields there are when one does not exist, and says when the last seconds have no picture.
- `veecut status --json` is short enough for an agent to read on a long video. `--captions` adds the caption pages.
- **None** in Canvas no longer takes Canvas away on a video without footage.
- First steps never lie on your files or on the prompt box.
- Sliders keep their full width in a narrow card, and the timeline shows the captions in the smallest window with large text, and the row of what you just added.
- A first cut opens with the pictures of your files, not with grey ones.
- **Look** in Export goes to the moment the note is about, and the times beside a result are where the change shows.
- "Background is locked" has a button that unlocks it, and the bars of the cinematic look are called Black bars on the timeline.
- "Cut 2 seconds at 0:20" cuts two seconds, and not everything between 0:02 and 0:20. The same for mute, slow, reverse, zoom and effects.
- A typed title keeps every word that is yours: "5 tips in 5 minutes", "For you", "I Do Not Have an Entry". Without words VeeCut no longer leaves "Your title" in a video made from the terminal.
- "Put the text at the bottom" moves the text that is there, and "move the title Day 1 up", "make the rocket bigger" or "make the name tag bigger" find the one you name.
- "Change Built piece by piece to Built by hand" finds a whole line, also one that ends with a full stop.
- "Unmute everything" brings back all that was muted, also the music and the voice of a faceless video.
- A caption look no longer makes the words small in a video that is only words.
- When VeeCut can't do what you typed it says what is wrong: "There is no staton.jpg here. There is only station.jpg.", "0:50 comes after 0:10.", "There is no clip 40." It never offers to cut or mute something by a guess.
- Words you are still typing are in the video when you press **Export**, go back to your projects or close the window.
- Another ratio keeps a tutorial or a screen recording whole, with its captions in place, also from the menu under the picture and on the cards in **Export**. Your background stays.
- A sound, a title or an effect you drop while an agent or a request is changing the edit lands in the new version and takes nothing back. It shows on the timeline at once where it needs a new track.
- Undo after you put another file in place of a clip brings back its pictures and its sound on the timeline.
- Keys go to the question on the screen. Delete no longer takes a clip away behind it, and Space no longer plays.
- A color you drag for the marked word is one step to undo. **Apply to all** keeps the effects the other clips have.
- **Reset** on a sticker brings back the size it came with.
- VeeCut asks before it closes on any work that is still running, also with Cmd+Q, and a project whose folder is gone can be left.
- Photos show in **Media** with ffmpeg 9. Their cards were gray.
- Several clips of one recording stand in their order in Projects also after a restart, and "3 clips are ready" says where they are.
- After you play a part, the playhead is back where you were.
- Effects work on titles, and the **Neon** title can be added.
- A voice-over can be added to a faceless video: it comes after the last sentence, and the video gets longer with its background, music and end card.
- "Change 40 minutes to 45 minutes" says so when the voice still says the old words.
- No message talks about ops, tracks and items any more. **Copy** still has the whole error.
- **Export** names everything the number at the top counts, also what your last request left to check, with a button that shows a cut-off picture whole.
- Clips on the timeline show only pictures from inside them, never what was cut away, and until a file is read the picture of its card.
- The green marks on the timeline show what your last request changed, also between crossfades, and no longer clips it did not touch.
- In a small window, or with large text, a suggestion that is too long makes way for a shorter one.
- A crossfade or any other transition no longer brings back what you cut out, not even one frame of it. Where something was cut, the last picture stands still while the two clips blend, and nothing of the cut part is heard. Put the crossfade on again in an edit you already have.
- "Make it vertical" shows a screen recording whole, with soft sides and the captions under it. Before, it cut the words off at both sides. Other wide footage is aimed at the person or the action.
- A vlog, a promo and a music video keep the shape of your footage. Wide clips made a tall video with most of each shot cut off.
- **Best moments** makes clips that somebody understands who saw nothing else: each opens on a line that stands alone, or on the question with its answer, and ends after the point. A last word is no longer clipped. When only two parts make sense alone, you get two clips.
- An answer you gave twice in other words is found, also when the takes are a minute long. "Cut the parts I repeat" keeps the second one, and the first cut tells you both times. A line you repeat on purpose stays.
- "The, the, the" is cut to one, and doubled words no longer fill **Needs a look**. The same line is there once.
- An opening title VeeCut picks is a whole line that makes sense alone, or the question of an interview, or there is none.
- A shorter talk keeps whole thoughts and whole answers together instead of single lines, and tells nothing twice.
- "Make it shorter" keeps the line that says what the video is about, drops a line together with the one that leans on it, keeps a question with its answer, and stays under the time you ask for.
- A shorter lesson goes from the first step to the result and the goodbye; it was the first third. A shorter talk keeps what a line announces, and a conversation opens on who is there or on the first real question, not on "How do you hear me?".
- `veecut transcript` reads like the edit: without the words that were cut and with the ones you corrected. `--source` still has the whole recording.
- Long recordings keep their full stops and capitals. The speech model left them out for minutes at a time.
- Each clip of **Best moments** lists only what there is to check in it, and the terminal says which clip a line is about.
- A shorter music video, vlog or promo ends with the song at a good place. The lyrics stay on the song, and the lines of a promo stay in order, one at a time, up to the last.
- Montages skip title cards and slates, and shots with black in them.
- A vlog, a promo or a music video shows a clip from beginning to end and at its liveliest moments, never the same seconds twice. It gets shorter when there is no more to show.
- A vlog, a promo and a music video start on the picture instead of black, so their cover shows something.
- Deleting, cutting or speeding up a clip leaves no single frame of it behind.
- A look with crossfades no longer moves the picture away from its captions.
- "Zoom in when he says…" on a screen recording goes to the pointer, or to what changes there.
- Speeding up a clip speeds up its movement and its fades too.
- "Make the colors warmer and more cinematic" is warm in dark shots as well.
- `veecut edit inbox` finds clips in a folder inside the inbox, and `--broll` takes a folder.
- A word you corrected stays corrected when captions are made again.
- A video is no longer quieter than others because of one loud moment.
- Cuts keep out of dips to black, clips shorter than 0.3 s without a word are gone, and **Check video** finds a single black frame between two pictures.
- A split title stays on screen at the split.
- A new project is no longer named after the camera's file. `IMG_0130` becomes "Short video, Dec 25"; a name you chose stays. A video made of several clips is named after its folder, its first line or the kind and the day.
- A large word behind your head that has no room in a new shape goes together with its cut-out, and VeeCut says so.
- When a change leaves a caption no room beside a face or a text, the answer says so and where.
- Lines such as `[ti:…]` in an `.lrc` file no longer count as lyrics.
- The ratio of the video has its menu under the picture in the smallest window and with large text too.
- "Give me the best moments as shorts" makes short clips, and words VeeCut did not understand on the first screen wait in the prompt box after the first cut. Several clips stand in their order in Projects.
- The cameras of a podcast count once in "10:00 → 8:35", and a lyrics file counts only the lines that are sung.
- Captions have one size through the whole video. A long word made its own caption smaller, so the size jumped from one caption to the next. Lines use the width there is, end where a phrase does and are at most three.
- **Bigger captions** makes every caption bigger, or says that there is no room.
- Words with a hyphen such as mag-ipon, i-check and araw-araw stay on one line, and so does a web address in a title.
- A faceless video without pictures shows one to three big words in one size, over nearly the whole width.
- Titles, quotes and counters no longer get a black box in front of a light shot. Words that would be hard to read there get an outline.
- The small captions of a documentary can be read on every picture, also where dark things lie in a light one.
- Large numbers have thick strokes. A "40" read as "10".
- The peso sign is as bold as the letters beside it in every font.
- Captions and large words keep off people in pictures and in B-roll, not only off the speaker.
- Making room for captions no longer zooms in until the mouth is off the picture.
- A new title goes over the head, not on the neck.
- A long line of a song becomes two captions, one after the other, not eight rows.
- Captions of a tutorial are as large as in other videos and get a soft dark glow on a white page. In a tall video they go under the picture.
- A video ends with its picture. After bigger captions, another look or another shape the last caption could go on for some frames over black.
- Captions of a tutorial no longer lie on the words of a slide or on captions that are part of the recording. They go where nothing is written, or the screen gets a little smaller and they stand under it. A title looks for a free place on the screen, too.
- Lyrics keep their lines when you change their size, their look or the shape of the video. Without a lyrics file each caption is a sung line, and no word shows seconds before it is sung.
- "Move the captions to the bottom" goes under the chin of a close face, not on the mouth.
- "Never cover my mouth" works in an edit whose faces VeeCut had not looked for yet.
- Captions of somebody who talks no longer jump between the hair and the chest when the camera moves closer. They have one height for the whole video, also after bigger captions, another look or another shape, and the camera moves less where they would not fit.
- A title or an end card on a close face goes on the chest in one or two lines, not over the eyes.
- Captions stay at one height while a title is there, with a clear gap to it, and a name tag on a close face no longer hides one.
- A title is always larger than the captions. With other words it stays where it is.
- An end card has letters of its own and never stands on a caption. When a face leaves no room for both, the captions pause while it shows. With black bars it stands in the picture.
- Stickers and corner pictures keep off the captions for as long as they are there.
- Words behind a person fill the picture from side to side and look out over the head, so they can be read.
- The lines of a promo have one look and one size.
- The opening title of a Tagalog video is a whole line that says something. In other languages than English and Tagalog VeeCut leaves it out.
- The job under a name is large enough for a phone, a quote no longer looks crowded, and the **Neon** title shows on a white page.
- A title, picture or sticker you add at the very end starts a little earlier in place of an error.
- Stop ends everything the AI agent started. A first cut it had left running in the background could go on for minutes and still change the project.
- A clip that shows another part of its recording gets captions for it.
- `veecut ops` says when a text lies over another text, and how to move it off. `veecut status` names pictures that hide other pictures.
- A caption takes its new words as plain text in `veecut ops`: `{"words":"What it should say"}`.
- An answer over MCP names the tool to call and not a command for a terminal.
- With several projects in a workspace, `veecut do` and `veecut ops` without `-p` say which one they changed. Notes from Studio name theirs, so the agent changes the open one.
- A podcast of two cameras with one microphone showed one camera nearly all the time. VeeCut now goes by the mouths and shows whoever speaks. When it cannot tell, the cameras take turns where sentences end, and it says so.
- Clips and vertical videos of two people in one picture showed whoever sat on the right side of the crop, often the one who listened. The crop now goes to the one who speaks. Where that is not clear the whole picture shows between soft sides.
- A cut to another camera inside a recording no longer keeps the crop of the shot before it.
- A podcast with a camera that stopped early or was switched on later gets its first cut, in step with the sound. Each camera shows only while it was recording.
- **Show the other camera** no longer takes the crop, the blurred background and the zooms of the camera before along, puts a clip that slipped back in step with the voice, and knows a camera again after you stabilized it.
- A name tag goes to the person: to the camera named after them, else to somebody who speaks and has no name tag yet. When VeeCut cannot tell, it asks for a time.
- **Make it vertical** and other shapes keep what you framed yourself: bars, your own zooms and crops. They work with a picture wider than the video, keep a split screen a split screen, aim footage without people at what there is to see, and name the shots that lose a lot by their times.
- Taking a picture out of a split screen no longer leaves half of the video black.
- A split screen, a mirror or a crop at one moment no longer moves pictures and captions at another.
- **Add zooms** knows its own zooms again in a video without a face.
- B-roll and pictures in a corner begin past the slate and the black a video opens with.
- A photo of the night in a documentary can be seen.
- A frozen picture is framed like the clips beside it after **Keep me in the center**.
- **Files** lists the first camera of a podcast once.
- **Cut the pauses**, **Speed up the silence** and **Make it shorter** no longer take out a voice-over, or the voice in a video laid over yours. A stretch is quiet only when nobody is heard in it.
- Captions stay on their words, and nothing is said twice, when you cut, trim, split, reorder, freeze or change the speed of clips with crossfades between them.
- Recordings you add later are listened to before anything is cut from them, and **Add captions** adds the ones that are missing.
- **Cut the pauses** leaves a stretch of sound in which nobody talks, such as a street or a crowd, and cuts only the quiet beside it.
- Pauses are found in clips that play faster, and in clips whose sound is on its own track.
- Music that repeats or reaches the end has no silent hole after a freeze, a new speed or a longer clip, and plays on under a clip you add at the end.
- A freeze or a clip put in between never breaks a word of a voice-over in two: the voice finishes the word and then waits.
- Notes move with their moment when you change the speed of a part.
- Putting cuts on the beat no longer swallows the end of a word in an edit without captions.
- A clip that plays backwards has no captions, and a speed ramp under a voice-over keeps the captions of the clip itself on its words.
- Freezing the first or last frame of a clip plays its animation once.
- **Follow** comes off when the video gets another shape, so the whole picture is back. It is refused where a cut-out speaker over the clip would show twice.
- A cut that begins again with the next word plays that word once under a crossfade, not twice.
- One loud word no longer keeps a whole export quieter than it should be.
- An agent that gives up says why, for example that its usage limit is reached.
- After the sound of a clip got its own track, VeeCut still knows what is said, so cutting pauses and phrases keeps working.
- A script, lines or lyrics can no longer come from a hidden file such as `.env`, or through a link that leads out of the workspace.
- `veecut say`, `music` and `render --audio` never replace a recording in `inbox/`, a sound in `my-sounds/` or a file an edit uses.
- Commands that VeeCut suggests can be pasted whatever is in the name of a file.
- Remarks and questions no longer change the edit: "the music is ok now" and "do we need music?" put another song in, and "I like the pauses" cut them. "Keep it", "too many zooms", "trim the music" and "cut to where I say …" no longer do the opposite of what you mean either.
- "This clip" is the clip you selected, or the one at the playhead. "Cut the pauses in this clip" changed the whole video; what cannot be done to one clip now goes to your agent.
- "Add a title Moon facts at the start" shows "Moon facts" at the start. The place was written on the picture too, and "at the end" landed at 0:00. Signs you type, such as ?, ! and hyphens, stay in titles, hooks and name tags.
- Everyday additions no longer send a simple request to an agent: "add calm music, not too loud", "add chill music but keep it quiet", "blur the background but keep me sharp".
- "Add calm music and make it quieter" turns the music down, not the whole video.
- A filter over the whole video, such as black and white, leaves the colors of stickers, shapes and text on top of it.
- Trying a request out never downloads anything. It names every model the request needs first, with its size, also the one for cutting people out.
- "Slow this down by 20%" plays at 80% of the speed, not at 20%.
- "Add music" says which song it replaced, and "add punch-ins" keeps the zooms you made yourself.
- "Start over" brings back the first draft after any change, also of a color or the sound, and Undo brings your edit back with the words you corrected in it. An edit you made by hand says that it has no first draft. Trying it with `veecut do --dry-run` changes nothing and says first when it would have to download something.
- `veecut do "blur the background" from=0:16 to=0:26` works: inputs go with plain words as they go with an action, also over MCP.
- A project from somebody else can no longer fill the disk with cleaned-up sound, or the memory with an endless font or color file.
- Found music, sounds and pictures are downloaded only over an encrypted connection.
- A Filipino voice works on a network with a proxy.
- A project with hundreds of files no longer reads pictures of all of them into memory when it opens.
- Speech with **Clean up voice** on came 25 ms after the picture. It is on the picture now.
- The last moment of a clip with a changed speed is no longer silent.
- The sound of an edit with a crossfade over music could end early.
- Music under somebody who speaks quietly was louder than the voice. It stays below it now when you add it.
- An edit handed to DaVinci Resolve or Final Cut Pro no longer plays the sound of clips over the main track, which is silent in VeeCut.
- A new zoom starts at the playhead, not at the start of the clip.
- Text in the Plain and Meter styles, and text that was turned, comes and goes the way you choose.
- The volume of a silent clip over the video no longer pretends to do something: turn on **Play its sound** first.
- Simple edits without an agent: `veecut do "cut the pauses and add captions"` understands plain English and Taglish, `veecut do` suggests what to improve next with real numbers, and `veecut do --list` shows all 28 actions. Each request is one step to undo.
- Cutting a speaker out is more than ten times faster, and what the furniture behind them does no longer flickers in and out.
- An edit handed to DaVinci Resolve or Final Cut Pro no longer plays the sound of clips over the main track, which is silent in VeeCut.
- Simple edits without an agent: `veecut do "cut the pauses and add captions"` understands plain English and Taglish, `veecut do` suggests what to improve next with real numbers, and `veecut do --list` shows all 30 actions. Each request is one step to undo.
- Simple edits without an agent: `veecut do "cut the pauses and add captions"` understands plain English and Taglish, `veecut do` suggests what to improve next with real numbers, and `veecut do --list` shows every action. Each request is one step to undo.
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
- Export in 4K, with the captions as an `.srt` or `.vtt` file and a cover picture beside the video, or save only those. You see your own video in every shape first, and about how large the file will be.
- See the picture an export is on and how long it still takes. Then play the finished video, show it in its folder, or copy the file and paste it in a chat.
- **Make it louder** beside a finished video that is quieter than others on TikTok and YouTube. It makes a second one.
- Earlier versions are pictures named after what changed, such as "Music added".
- Search the shortcuts. Cmd+B splits, P points at a spot to ask about, and Shift with the arrows goes five frames.

### Changed

- A voice-over is one download with one count to 100%, and its file is named after the voice and its first words.
- The first screen shows the ten kinds of video and your projects as pictures. The options sit behind one icon, and what your computer lacks shows only when your video needs it.
- **Auto-edit** is now called **Make a first cut**. Files you drop stay where they are instead of being copied to `inbox/`.
- First steps is a small card that ticks itself. Close it once and it stays closed.
- The editor has a new look, with icons, cards you can look at before you add them, and fewer words. A plus on every card puts it at the playhead.
- Styles are large cards on your own picture: click to try one, then Apply. Looks you saved stand first. **Media > Stock** is free footage as a grid with the licence in one word, and **Credits** is one list with a tick when all is well. It is there once you use something you found.
- The shape of a video goes by where it is for: TikTok and Reels, YouTube, Feed or Square.
- Media shows a sound by its waveform and a video by the person in it, and leaves out the sounds that come with VeeCut.
- Messages appear over the picture and go away by themselves. Errors stay until you close them.
- Tracks with nothing on them stay hidden until you drag something in.
- The keys for the tabs follow their new order: Cmd+1 Media, Cmd+2 Audio, Cmd+3 Text, Cmd+4 Captions, Cmd+7 Looks. Five seconds back and forward are now Shift+J and Shift+L.
- The keys for the tabs follow their new order: Cmd+1 Media, Cmd+2 Audio, Cmd+3 Text, Cmd+4 Captions, Cmd+5 Effects, Cmd+6 Transitions, Cmd+7 Looks, Cmd+8 Stickers.
- Settings for the selected item use one kind of row. Double-click a slider to reset it.
### Fixed

- A first cut no longer starts on, or flashes with, a title card or another shot that stands between two answers.
- A quiet recording keeps its words. A microphone far away made VeeCut take most of the speech for silence and cut it.
- No clip of an automatic cut is shorter than 0.4 seconds.
- After every edit that cuts speech, VeeCut listens to the result and names the words that may be cut off, at the times they play now.
- VeeCut listens to the same recording only once, also for a new project or under another file name.
- Several cuts in one list take out the parts you named. Before, each cut moved the ones after it onto other words.
- A clip that loses its first part in a cut keeps its id.
- Captions get the size you ask for. A long word makes only its own page smaller, not every page, and VeeCut says how many pages are.
- Titles, hooks, lower thirds and small pictures without a place of their own stay off the speaker's face. When one you placed covers it, `veecut ops` says so and gives the change that moves it off.
- `veecut edit` without `--kind` looks at the files, chooses the kind of video and says why. A screen recording becomes a tutorial in its own shape, not a cropped short.
- `veecut edit` takes a folder, and several recordings go into one edit. Before, it used the first and said nothing about the rest.
- An edit that misses something says so before it starts, all at once, with a command that works.
- `veecut status` shows the id, time, volume and mute of each item, and the files in `inbox/` that no edit uses yet. In a new workspace it says how to start.
- `veecut style set` refuses a setting or value that does not exist and names the ones that do. Before, a misspelled setting was accepted and did nothing.
- `veecut fonts` leaves out the fonts the system hides and names each font once.
- `veecut qa` says when it did not check the words.
- Searching for spoken words finds the nearest ones when nobody says exactly that, such as "we've" for "we have" or "railcars" for "rail cars".
- `veecut ops` no longer lists caption boxes after changes that have nothing to do with captions.
- Music never makes the video longer. `veecut add` and the MCP tool `add` put it under the whole edit the way Studio does: faded, repeated to the end and lower while someone speaks.
- A clip you move to another place takes its captions, titles, overlays, sounds and notes along.
- Freeze a frame: `veecut clip freeze --at 12` holds the picture for two seconds, and captions, titles and music stay in time.
- Play a clip backwards with `veecut clip reverse`, with or without its sound. Use it again to play it forwards.
- Speed ramps with `veecut clip ramp`: fast in, fast out, slow middle, fast middle or pulse, each light, medium or strong. The sound keeps its pitch.
- Take the shake out of a clip with `veecut clip steady`. It says how much shake is gone and how much closer the picture got.
- Put a clip's sound on its own track with `veecut clip sound`.
- `veecut clip follow` keeps the person or the action in the picture when wide footage fills a vertical video.
- `veecut beats` finds the beat of a song, moves your cuts onto it with `--snap` and marks it with `--mark`.

### Fixed

- An edit with a crossfade and music could lose its sound after the crossfade. This happened now and then with ffmpeg 9.
- A clip you made longer could keep showing its old last frame in the preview.
- Earlier versions and earlier exports show pictures.
- Every card in Connections says at a glance what it costs and what leaves your computer. Agents you don't have wait under one button.
- Quitting asks one short question.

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
