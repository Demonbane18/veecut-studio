# Talking head, long

YouTube or the Facebook feed: one person talking to camera, usually several minutes, published horizontal (or 4:5 for the feed).

## When to use it

The user recorded a longer talk to camera and wants it as one horizontal video. It is also the default for `veecut edit` when the style format is `horizontal`. For short vertical cuts of the same recording, run `clips` on it afterwards.

## Ask first

- Where it goes, if they have not said: YouTube (16:9, the default) or the Facebook or Instagram feed (pass `--aspect 4:5`).
- Whether they want a title or hook card. The recipe adds no automatic hook for long videos; add one with `add_text` if they want it.

## Command

```
veecut edit inbox/episode-12.mp4 --kind talking-head-long --json
veecut edit inbox/episode-12.mp4 --kind talking-head-long --aspect 4:5 --json
veecut edit inbox/episode-12.mp4 --kind talking-head-long --broll inbox/office.mp4 inbox/chart.png --json
```

## What the recipe does

- Makes a 16:9 project (or the `--aspect` you pass) and transcribes the recording.
- Cuts pauses the natural way, over 0.55 s, keeping a breath of 0.14 to 0.24 s (over 0.25 s when the style pace is `tight`). Stutters, false starts and high-confidence retakes are cut, keeping the last take; the rest go in the review list.
- Keeps the face in frame when the crop changes the shape of the picture.
- Punches in to 1.10x about every 7 s, at most 10 s apart, at cuts and phrase boundaries.
- Adds no automatic hook.
- Uses each `--broll` file once as a full-frame cutaway of at most 3 s, muted, at a sentence start after the first 3 s, spread evenly through the video; stills get a slow push-in.
- Adds captions in the style's mode, moved off the face. Their outline keeps them readable without a box.
- Adds a ducked music bed (11 dB under the voice, 1.5 s fades) from `--music` or `my-sounds/music/` when the style sound is `sfx_music`, and sound effects on text from `my-sounds/sfx/` (the built-in kit's tick when that folder is empty) unless the style is `voice_only`.
- Renders `outbox/<slug>-v1.mp4` and checks it.

## Editing rules

From Herk Edit Kit's playbook (MIT), adapted to long form:

- Cut between phrases at real silence, never inside a phrase. Keep at least about 0.08 s after a word ends. Never speed the voice up.
- Drop a filler only when there is silence on both sides of it. Keep the last clean take of a retake. Ask before cutting emphatic repetition ("never, never").
- Fewer cuts between phrases beat many cuts inside them. The version that worked in the playbook ran 5 s longer.
- The first seconds still matter: open on a claim or a question, not a greeting or a logo. Show the list of what is coming early, and call back to the opening at the end.
- Text and graphics land within 2 frames of the spoken word, at most 0.15 s early. A graphic shows the example, the evidence or the consequence, not the same words again.
- Every shot moves: stills and long static shots get a slow push-in.
- The horizontal version gets its own framing and text placement; do not just crop the vertical one. `veecut render --aspect` re-places text and captions.
- Music sits about 11 dB under the voice (9 to 14 dB), ducked under speech. Sound effects follow visible actions, not every cut.
- Master near -14 LUFS (`/audio/target_lufs`), and never fade the last spoken word.

## Common notes

Try `veecut do "THE NOTE"` first, in the user's own words. The rows below are what it understands, or what to do when it says it cannot.

| Note | Fix |
| --- | --- |
| "Too many zooms" | `patch` the clips with `{"zooms":[]}` and keep the ones on key lines |
| "Add a title at the start" | `veecut do add_title text="How I edit in 10 minutes"` |
| "Put my name on screen" | `veecut do name_tag name="Maria Santos" role=Founder` |
| "Blur my background", "Smooth my skin", "Remove my background" | `veecut do "blur the background"`, `veecut do "smooth my skin"`, `veecut do remove_background file=PICTURE` or `color=#FFFFFF`. `strength=off` takes the first two off; `from=0:05 to=0:10` keeps them to a part. |
| "I said that twice", "cut the parts I repeat" | `veecut do cut_retakes`. It also finds an answer given again in other words, keeps the second take and says how much shorter the video is. `which=all` takes the uncertain ones too; read both in `veecut transcript` first. |
| "Chapters for YouTube" | VeeCut has no names for them, so write them: find where a new question or topic starts in `veecut transcript`, and list `0:00 Name`, one a line, at least three, each 10 s or longer, for the description. Do it last, after the final cuts. |
| "Chapter cards" | `veecut do add_title text="1. Pricing" at=1:20` at each section start (times in `veecut transcript`) |
| "No captions on YouTube" | `veecut captions --mode off`, and offer `veecut transcript --srt` for a subtitle file instead |
| "Cut this section" | `veecut cut-phrase "SECTION WORDS"`, with the words from `veecut transcript`. If it repeats, ask which match and pass `--occurrence N`. |
| "Vertical teaser" | `veecut edit SAME-FILE --kind clips --clips 1` |

More in `reference/editor-api.md`, relative to the loaded `SKILL.md` directory, never the workspace root.

## More skills

`veecut skills recommend --kind talking-head-long` lists catalog skills from the `editing` and `shorts` categories.
