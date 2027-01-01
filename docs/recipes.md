# Kinds of video

A recipe makes the first draft. It decides by rule where to cut, when to punch in, where captions go and how loud the music sits. The rules read the transcript, the sound and where your face is. No agent or language model takes part.

## Ten kinds of video

All ten were made from real recordings before version 0.4.0 came out. The first three have been used the longest. Every first cut lists what VeeCut was unsure about, so look at that before you share it.

| Kind | For | What the recipe does |
| --- | --- | --- |
| `talking-head-short` | Reels, TikTok, Shorts | 9:16, cuts pauses and retakes, face crop, 1.15x zooms so no shot runs past 2.8 s, hook text, captions off the face, B-roll from `--broll`, music and sound effects from your style |
| `talking-head-long` | YouTube, Facebook feed | Natural cuts, 1.10x zooms about every 7 s, captions off the face, B-roll from `--broll` |
| `tutorial` | Screen recordings | Natural cuts, word-free silent stretches of 2 s or more played 2 to 8 times faster with a speed label (narration always at normal speed), captions where nothing is written: at the bottom, at the top, or under the screen, which gets a little smaller. None when the recording has captions in its picture already, as with talking heads |
| `podcast` | Podcasts, interviews | One camera: gentle zooms. Two to four cameras: synced by sound, cuts to whoever speaks, by the microphones or, when they share one, by their mouths. A camera that began later or stopped early shows only while it was recording. The sound is that of the first file |
| `clips` | Long video to shorts | Finds the strongest 20 to 60 s moments that make sense by themselves, a question together with its answer, and makes one vertical draft per moment. When there are fewer than you asked for, it makes fewer. Each clip lists only its own notes to check. With two people in the picture the crop shows the one who speaks. Optional `--broll` cutaways follow each clip's own sentences. |
| `vlog` | Trips, days, events | Footage cut to the music's beat, each second of it used once and the liveliest moments first, photos panned and zoomed. Without a song VeeCut makes the music |
| `explainer` | Faceless narration | Ordered images/video per sentence, hold/push/glide motion, heading cards, ducked music; without visuals big captions on a moving background whose colors suit the subject |
| `promo` | Launches, ads | Lines of copy in one look and size, slammed on the beat over footage, ending on a call to action. Without a song VeeCut makes the music |
| `music-video` | Songs, lyric videos | Footage cut on the beat, one caption per sung line, from LRC or transcribed from the song |
| `documentary` | A talking head as a fast documentary | Pictures on the lines that name something to show, re-coloured, with your face on the others, cut effects, word-by-word captions, a click on every change and a music bed cut under the punchline |

Shorts and clips are 9:16, and an explainer follows `format` in your style. Everything else keeps the shape most of your footage was filmed in. `--aspect 9:16`, `16:9`, `1:1` or `4:5` chooses another one. Then each shot is aimed at the person or the action in it, and VeeCut says when a lot is cut off.

A video is named after your file or folder. A name that a camera made up, such as `IMG_0130`, becomes the kind and the day: "Short video, Dec 25". So does the name of a video made of several files, unless you gave it lines to show; then it gets the first one. `--name` gives it another.

Most rules come from Herk Edit Kit's editing playbook. The documentary edit follows NextPhase Editor V1's published measurements. [CREDITS.md](../CREDITS.md) says what came from whom.

## Edit from the terminal

Studio runs the same recipes. In a terminal:

```sh
mkdir my-videos && cd my-videos
veecut init                 # inbox/, outbox/, your style and rules, the agent skill
cp ~/Movies/take1.mp4 inbox/
veecut edit                 # edits the newest video in inbox/ and renders outbox/<slug>-v1.mp4
veecut studio               # opens the desktop editor on the same projects
```

Without `--kind`, VeeCut looks at the files and says in one line what it chose and why: a screen recording becomes a tutorial, a tall talk a short, a talk over three minutes a long video, two cameras of the same talk a podcast, pictures with a narration an explainer, and clips with a song a vlog. `veecut edit --kind tutorial` (or any kind above) decides it yourself.

Name several files or a folder and each gets its part: `veecut edit inbox/trip --kind vlog` takes the clips, the song and the text in it. Folders right inside it count too. Several recordings follow each other in one edit. `--broll` takes files or a folder of them for the pictures and clips over your video. When something is missing, `veecut edit` lists all of it before it starts, with a command that works.

Want clips about something? `veecut edit inbox/talk.mp4 --kind clips --about "navigation, descent"` takes only moments in which one of these words is said.

To review before exporting, use `veecut edit --no-render`. It saves the timeline and prints a preview command for each project. For a numbered draft, run `veecut render -p SLUG`. Add `--aspect 9:16` for another shape: only that file changes, a screen recording stays whole, and captions and faces keep their place. All shapes and section tests share one version sequence. `veecut status -p SLUG` lists drafts, sections and named finals separately, and the captions with their words only if you add `--captions`.

Use `veecut render -p SLUG --range 2-5` to test three seconds. Add `--final` to check final quality without replacing your delivery. The test gets its own `-section.mp4`. If you use `--out`, choose a new file, not an outbox draft or final name. **For a full video, `--out` and `--final` can still replace an earlier file.**

To look at an edit without rendering it, `veecut frame --at T` saves one finished frame and reports where the caption sits, and `veecut frames` saves a contact sheet. These check frames stay in the project's `.cache/` by default. Both commands refuse destinations in `inbox/` or `outbox/`, including symlink aliases. `veecut ops` says when captions had to get smaller, move or hide, and when a text or picture covers a face, with the op that moves it off.

The [command line reference](architecture.md#command-line-veecut) has every command.

## The faceless explainer

Record your own short narration and arrange owned or licensed visuals in story order:

```sh
veecut edit --kind explainer --voice inbox/narration.m4a --broll inbox/chart.png inbox/demo.mp4 --motion glide --music my-sounds/music/bed.mp3
veecut edit inbox/narration.mp4 --kind explainer --broll inbox/chart.png inbox/demo.mp4 --motion hold --no-render
```

No recording? VeeCut can speak a script, in English or Filipino and in the voice you choose:

```sh
veecut voices
veecut edit --script inbox/script.txt --voice Ximena --broll inbox/chart.png inbox/demo.mp4
```

The script is a text file or the words themselves. A voice needs one download, and VeeCut names the size first; add `--download` to agree. Numbers, dates and pesos are read out, and the captions show exactly what you wrote. The same `--script` makes a documentary with `--kind documentary`. To add a voice-over to an edit you already have, use `veecut say "…" --captions`. [Higgsfield](generate.md) has more voices, songs and sounds, for credits and with the price first.

Without pictures the words stand large on a background that moves gently for the whole length, in colors that suit what you talk about: green for money, blue for phones and computers, and so on. `veecut do "make the background blue"` changes the color, "stop the background from moving" holds it still, and "remove the circles in the background" leaves it plain. By name that is `veecut do background color=#2A5CFF circles=still`, or `circles=none`. Add `--find`, or say `veecut do "find pictures"` later (`"hanapan ng pictures"` works too), and VeeCut looks for free pictures of the things you name, in English or Taglish. Each one shows only while its thing is talked about, and the words carry the rest. Searching sends those words to the picture sites, so VeeCut only does it when you ask.

Afterwards you can still change what was read. `veecut do "voice over: follow me for more"` adds a sentence at the end, and the video gets longer. `veecut do change_voice voice=man` has the same script read by somebody else, `veecut do say_instead wrong="40 minutes" right="45 minutes"` changes what the voice says, and captions and pictures stay on their words.

Without `--voice`, an audio source supplies narration, or the first video supplies its sound when no audio source is given. `--voice` always takes precedence. Visuals repeat to cover narration; short B-roll repeats within its sentence without shifting later shots. Visual video audio stays muted. Music follows the style's sound setting.

`--motion hold` leaves framing still, `push` adds a smooth 1.0x to 1.12x zoom, and `glide` adds restrained zoom and alternating focus movement. These options apply to images and videos and are valid only for `explainer`. Without one, the recipe chooses the motion. On the first screen of the app, choose **Faceless video** and add your narration, the pictures and clips in the order they play, and a song if you like. The sliders icon has the **Movement**.

Write an original factual script and plan its visual beats before recording. Inspect each beat with `veecut frames -p SLUG` and `veecut frame -p SLUG --at T`, then render with `veecut render -p SLUG` and watch the whole draft. After approval, use `veecut render -p SLUG --final`. Original media stays unchanged.

This workflow uses VeeCut's shared Rust preview and export compositor; it installs no external renderer or generation model. Own recordings and local transcription need no paid generation API, though transcription setup may download a model and a connected Groq uploads audio. Generated characters and depth or parallax remain external: import finished, rights-cleared clips normally. See [CREDITS.md](../CREDITS.md#faceless-and-animated-shorts-source-review) for the reviewed packs' licences and limits.

## The documentary edit

`veecut edit --kind documentary` turns a talk to camera into a fast documentary in the style of NextPhase Editor V1.

- Pictures cover the lines that name something to show, each re-coloured (teal, mono, warm, cold or natural) and slowly pushed in, while your own camera stays as it is. A photo of the night is made brighter instead.
- Your face stays on the other lines. With enough pictures that is about 30 percent of the time. With only what `--find` finds it can be most of the video, so add your own pictures and clips with `--broll`.
- Between pictures sit cut effects: a one-frame white box, a negative, a datamosh, a 3x3 tile reveal, a rack focus or a whip.
- Small captions appear word by word; stressed words, numbers and words like "nothing" get display words.
- Every picture change gets a click, and the music bed runs under your voice and cuts out under the punchline.

The pacing, levels and type sizes are Editor V1's published measurements; VeeCut copies none of its code, text or sounds (see [CREDITS.md](../CREDITS.md)).

```sh
veecut edit inbox/take.mp4 --kind documentary --find --music my-sounds/music/bed.mp3
veecut edit inbox/take.mp4 --kind documentary --broll inbox/office.mp4 inbox/chart.png
```

`--broll` brings your own pictures and clips, or a folder of them. They go first. `--find` searches free footage for the rest of the lines. On the first screen of the app these are **Add pictures** and **Find free ones**.

VeeCut first works out what the whole video is about: a volcano, a dish, a player, a mission. That gets the most pictures, from its article in Wikipedia, and it decides what other words mean. "The cone" shows that volcano and no other cone. Things a line names, such as keys, a phone or garlic, show while they are named. Verbs, times and amounts are never searched for, and NASA is only asked for videos about space, flight or the weather. A picture that is not sure to fit is left out, and so are titles about abuse, violence or sex. Where nothing fits, you stay on screen. **Found footage is still matched by words, so look at every picture before you publish.**

## Found footage and rights

`veecut find "IDEA"` searches the NASA Image and Video Library, Wikimedia Commons, the Internet Archive and Openverse, plus Pexels when you have connected it or `PEXELS_API_KEY` is set. It numbers the results and saves a contact sheet to `.veecut/find/last.png`. The app has the same search in **Media > Stock**.

`veecut find "calm piano" --music` and `veecut find "door slam" --sounds` search Openverse and Wikimedia Commons for songs and sound effects. They list only what a published video may use, with the page where you can listen. Share-alike music is left out: a video that plays it would have to go out under the same licence.

`veecut fetch N` downloads number N into `footage/` (at most 150 MB for a video, 80 MB for music, 40 MB for a picture, preferring medium-size renditions), checks that it really is what it says it is, and adds it to the project with its source, licence and credit line. `--find` does the same for each run of pictures, up to 24 files per edit, and skips anything flagged. A fetched file keeps its licence record (`<file>.source.json`) wherever you use it later, for example as `--broll` in another edit.

Each file keeps its own licence, recorded in the project. `veecut sources` shows the rights table; `veecut sources --credits` prints credit lines for the video description.

| Licence | VeeCut |
| --- | --- |
| Public domain, public domain mark, CC0 | Allowed |
| CC BY, CC BY-SA | Allowed; the credit line says the work was re-coloured, cropped and cut |
| Pexels License | Allowed; credited as "Photo by NAME on Pexels" |
| Non-commercial (NC) | Flagged: no commercial use |
| No derivatives (ND) | Flagged: VeeCut always re-colours, crops and cuts |
| GFDL only | Flagged: it needs the whole licence text shipped with the video |
| Fair use, non-free, unknown or missing | Flagged: a person must decide |
| NASA files whose credit names someone else or that mention copyright | Flagged: only NASA's own media is public domain |

A final render refuses flagged files you have not approved; drafts still render. Check the file's page and licence, then press **Approve** in **Media > Credits** in the app, or run `veecut sources --approve ASSET` yourself in a terminal. Approval is yours alone: `--approve` needs an interactive terminal, agent `ops` cannot approve or unflag a source, and the MCP `sources` tool has no approve option.

To make missing pictures instead of finding them, see [Higgsfield](generate.md).

## Clip tools

Name a clip by its id from `veecut status --json`, or give `--at SECONDS` for the main clip playing then. Each command is one undo step and leaves your recording as it is. Captions, titles and music stay in time.

| Command | What it does |
| --- | --- |
| `veecut clip freeze --at 12 [--seconds 2]` | Holds the frame at 12 seconds |
| `veecut clip reverse [CLIP] [--sound]` | Plays it backwards, or forwards again |
| `veecut clip ramp [CLIP] --curve fast-in` | Speeds it up and down: `fast-in`, `fast-out`, `slow-middle`, `fast-middle`, `pulse`, or `none` to take it off. Add `--strength light`, `medium` or `strong`, and `--mute` for no sound |
| `veecut clip steady [CLIP] [--strength medium]` | Takes out camera shake; `none` goes back to how it was filmed |
| `veecut clip sound [CLIP]` | Puts its sound on its own track |
| `veecut clip follow [CLIP]` | Keeps the person or the action in the picture, for example wide footage in a vertical video |
| `veecut beats [SONG]` | Finds the beat. `--snap` moves your cuts onto it, `--mark` marks it on the timeline |

The files these make go to `media/` in the project's folder. The project needs them, so keep that folder when you move it.

## Stickers

`veecut sticker fire --at 5` puts a sticker on the video for three seconds, clear of the face, the captions and other stickers. Names work in English and Tagalog. `--for 4` sets how long it stays, and `--loop pulse`, `float`, `wiggle`, `spin`, `blink` or `shake` what it keeps doing. A picture file of your own works in place of a name. `veecut sticker` lists the built-in ones, and `veecut sticker --find heart` searches them.

## Blur or replace the background

`veecut do "blur the background"` softens what is behind you in the whole video. `strength=soft`, `medium`, `strong` or `off` sets how much, and `from=0:05 to=0:10` after it keeps it to a part. `veecut do remove_background file=beach.jpg` puts a picture behind you, and `color=#FFFFFF` a color.

Cuts, speed, crops and mirroring keep working, because nothing is copied to another track. VeeCut says how long it will take before it starts. Another strength afterwards is instant. Clips without a person stay as they are, unless you select one.

## Smooth skin

`veecut do "smooth my skin"`, or "pakinisin ang balat ko", makes blotches, pimples and shine weaker in the clips that show you. Pores, eyes, lips, hair and the rest of the picture stay as they are. `veecut do smooth_skin strength=light`, `medium`, `strong` or `off` sets how much, and `clips=this` keeps it to one clip.

VeeCut looks for your face first, so a wall or a table in the colour of your skin is left alone. Where it finds none it goes by colour, and tells you to check.

## Cut-out and the mega word

`veecut cutout --at T --dur D --mega WORD` cuts you out of your own camera inside one main-track clip and puts a huge red word behind your head, between the picture and your cut-out. `--world FILE` places a picture behind you; `--outline W` sets the white sticker edge (default 0.006 of the frame height).

The cut-out runs MODNet (Apache-2.0) in Rust with tract. The first cut-out or blurred background downloads the model once, about 26 MB, to `~/.veecut/models`, and checks it against a pinned SHA-256; masks are cached in the project. Once the model is there, the documentary recipe adds mega words by itself. `veecut doctor` says whether it is downloaded.

## The sound kit

VeeCut synthesizes its sound kit and writes the WAVs to `.veecut/sfx/v3/`. `veecut sfx` lists the files, including clicks, film cues, a chiptune loop, `calm` (a quiet music bed for talking), Graphite's `tonal_pop` and `shimmer`, and Eyeshine's `forest_night`, `heart_thud`, `breath_in`, `breath_out` and `twig_snap`. In Studio, the Audio tab plays them and adds them at the playhead.

The documentary edit places each hit 8 ms after its picture change at a fixed level under your voice (clicks 4.5 dB under). Other recipes use your files from `my-sounds/sfx/` when text lands, or the kit's tick when that folder is empty.

## Built-in music

VeeCut makes five kinds of music itself:

| Name | Also | Good for |
| --- | --- | --- |
| Calm | `pads` | a voice, something calm or serious |
| Gentle | `plucks` | a tutorial, a story |
| Upbeat | `beat` | a vlog, a product |
| Arcade | `arcade` | a game, a list |
| Night forest | `forest` | a dark story: wind and crickets |

`veecut music calm` puts one under the edit, and `veecut edit … --music calm` makes a first cut with it. A vlog or a promo without a song gets Upbeat: as long as its footage or its lines, up to a minute for a vlog, with every cut on a beat. Calm, Gentle and Upbeat end with a last chord, so run `veecut music` again after you change the length. Nobody holds rights in this music. `veecut music calm --seconds 30 --out intro.wav` saves one as a file.

## Voice-overs from your microphone

`veecut record` counts to three, records until you press Enter, and puts the take on the voice track after the one before; `--at 12` puts it at 12 seconds. Music under it goes down. Wear headphones when the video plays while you talk. The recordings are in the project's `media/` folder.

## The words check

`veecut qa outbox/<slug>-v1.mp4 --words` transcribes the render again and compares it with your transcript. It lists words that went missing or came back different, and says whether a cut sits within 0.25 s or a sound or music clip starts within 0.15 s of each. Run it before a final: a click or the bed can mask a short word. It runs locally unless your config picked Groq.

Without `--words`, `veecut qa` checks the file's size, length, loudness, true peak and black frames.
