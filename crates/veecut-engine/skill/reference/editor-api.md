# Editor API

Every change to a project is an op: a small JSON object with an `"op"` name. The command line, the MCP server, the desktop editor and you all use the same ops. An op either applies fully and leaves a valid project, or fails with a plain error and changes nothing.

```
veecut ops '{"op":"cut_range","from":5,"to":7}'      one op
veecut ops '[{...},{...}]'                           several ops, all or nothing
veecut ops --file ops.json                           ops from a file (best on Windows)
veecut ops -                                         ops from standard input
```

`veecut schema` lists every op with its fields and types on one short page, and `veecut schema OP` prints the full JSON schema of one. `veecut list transitions` (or `effects`, `filters`, `animations`, `shapes`, `stickers`, `fonts`) prints the names you can use with one line about each. `veecut undo` restores the project as it was before the last change, and `veecut redo` brings it back.

This file is long. For one change, search it for the op's name, or for the user's words in [Notes and the ops that fix them](#notes-and-the-ops-that-fix-them).

## Times, places and ids

- Times in ops are timeline seconds: where things are in the edited video, after the cuts. 2:05 is `125`.
- In one list of ops every time means the edit as it was before the list. Send all the cuts you planned from one transcript together, in any order: an earlier cut does not move the words the next one names, and a range that is already gone is not an error. The start of the edit, `0`, stays the start. `index` counts the clips as they are when that op runs, and `set` writes its value as given.
- `veecut transcript` shows sentence `source_start`, `source_end`, `timeline_start` and `timeline_end` to millisecond precision. `--json` returns numeric seconds; a cut endpoint is `null` (`(cut)` in text). Repeated source words use their first placement in this sentence view. For quoted words and every occurrence, use `veecut transcript-search "PHRASE" --json`; do not infer phrase boundaries from a whole sentence.
- Positions are fractions of the frame. `{"x":0,"y":0}` is the top-left corner, `{"x":1,"y":1}` the bottom-right, `{"x":0.5,"y":0.5}` the center.
- Sizes of text are fractions of the frame height. `0.045` is a medium caption.
- `veecut status --json` lists every track with its items. Each item has an `id`, a `start` and a `duration`. Clip ids look like `clip-3`, text ids like `text-1`, caption pages like `cap-12`. Assets have ids like `asset-1`. Caption pages are listed only with `--captions` (MCP `captions: true`).
- The standard tracks are `main` (the magnetic main track), `broll`, `text`, `captions`, `music` and `sfx`. Some recipes add a `voice` track. On the main track, clips play back to back and their starts are computed, so you change their order, not their start.
- Edits on the main track keep every track in sync. `cut_range`, deleting a main clip and trimming one shorter cut that time from all tracks. Inserting a main clip before the end (`add_clip` with `index` or `start`, `duplicate`) or trimming one longer pushes later items on every track along; appending at the end moves nothing. Items that start at or after that point move; an item that runs across it stays where it is, so `split` that track there first if its second half should move too. A main clip that changes places with `move` takes along what belongs to it (see [move](#move)). When the voice is on its own track (podcasts with `--voice` or several cameras, explainers), new picture time has no voice under it; add the matching voice piece with `add_clip` on the `voice` track.

## Cutting spoken words

```sh
veecut transcript-search "the words to remove" -p SLUG --json
veecut cut-phrase "the words to remove" -p SLUG --json
```

Search matches whole spoken words, ignoring case and punctuation. When nobody says exactly that, `near` lists the nearest spoken words ("we've" for "we have", "railcars" for "rail cars", a word a letter off), each with the `occurrence` of its own words. Cut one with those words; `cut-phrase` never cuts a near match by itself, and its error names them too. Results list 1-based `occurrence`, `asset`, `sentence`, matched `words`, and `source_start`, `source_end`, `timeline_start`, `timeline_end` in seconds rounded to milliseconds. Each word has the same time fields, `id` and `text`. These are transcript-derived timings, not a guarantee that transcription matches the audio exactly.

If several matches exist, ask which one to remove and pass `--occurrence N`. A missing phrase, an invalid occurrence or an ambiguous cut changes nothing. Search again after an edit because occurrence numbers and timeline times can change.

`cut-phrase` maps words through cuts and clip speed, applies one atomic ripple cut, and saves one undo step. Its JSON includes `phrase`, the selected match in `cut`, the generated `op` and its `applied` result. Words must be consecutive in the transcript and still present in the edit; a removed intervening word breaks the match. Do not calculate these cuts yourself.

Both commands accept `-p` as a slug, project folder or `project.json` path. MCP equivalents are `transcript_search` with `{"phrase":"the words to remove","project":"SLUG"}` and `cut_phrase` with the same fields plus optional `occurrence`.

## The ops

Ops are checked before anything is saved. A misspelled or unknown field, a start before 0, or a value no render can use is refused with the reason, and the whole list changes nothing. A list that leaves the project as it was prints `Nothing changed.` and adds no undo step; an empty list is an error.

### cut_range

Removes a stretch of the timeline from every track and closes the gap. Use it for explicit time ranges, pauses or visual-only stretches. For spoken words, use `transcript-search` and `cut-phrase` above. A range that runs past the end cuts up to the end; one that removes nothing is refused and says how long the project is.

```json
{"op":"cut_range","from":12.4,"to":14.1}
```

### split

Splits items at a time. Without `track`, every item crossing that time is split.

```json
{"op":"split","at":8.0}
{"op":"split","at":8.0,"track":"main"}
```

### trim

Moves an item's edges, in timeline seconds. On a main-track clip the change ripples through every track: trimmed time is cut everywhere, and added time makes room everywhere. A trim may also reach outward to bring back source that was cut, as long as the source file is long enough.

```json
{"op":"trim","item":"clip-4","start":10.2}
{"op":"trim","item":"clip-4","end":12.6}
```

### move

Main-track clips move by `index` (their place in the sequence, 0 is first). Other items move by `start`. `track` moves an item to another track.

A main clip takes along what belongs to it: the captions of its words, its voice when that is on a track of its own, and the titles, overlays, sound effects and notes that lie on it. Music stays, and so does anything that runs over the whole of another clip. Where a narration or a song sets the times (explainer, documentary, promo, music video), the captions, voice and titles stay with the sound and only overlays go along. There is nothing to rebuild after a move.

A clip that leaves the main track for another one closes the gap, as `delete` does; a clip that joins the main track makes room for itself.

```json
{"op":"move","item":"clip-7","index":0}
{"op":"move","item":"text-2","start":4.5}
```

### delete

Deletes an item. Deleting a main-track clip also cuts its stretch of time from every other track, music included. On other tracks the gap stays.

```json
{"op":"delete","item":"text-1"}
```

### duplicate

Copies an item and places the copy right after it. On the main track, later items on every track move along.

Duplicating a recording does not copy the caption track. `veecut captions --rebuild --keep-matching` (MCP `captions` with `rebuild` and `keep_matching`) captions every replay from the transcript and keeps the current words on pages that still start and end at the same time, so the user's corrections survive. Without `--keep-matching` every page follows the transcript; the result says how many pages had other words, and `veecut undo` brings them back.

```json
{"op":"duplicate","item":"clip-2"}
```

### add_clip

Puts part of an asset on a track. Without `track` it picks one by the asset's role: the main recording goes on `main`, other footage and images on `broll`, sound effects on `sfx` and other audio on `music`. Without `start` or `index` a main-track clip goes at the end; inserted earlier, it pushes later items on every track along. `src_in` is where in the source file the clip starts; `duration` defaults to the rest of the file, or 3 s for an image. `frame` places the clip on part of the canvas (picture in picture); without it the clip fills the canvas. Give only its size, `{"w":0.4,"h":0.3}`, and VeeCut finds a place clear of the speaker's face; with `x` or `y` it looks along the other side. `volume` is a linear gain (1.0 unchanged, 0.5 about -6 dB). `duck` lowers the clip while someone speaks; music is ducked by default. Music never makes the video longer: it stops, faded out, where everything else ends.

```json
{"op":"add_clip","asset":"asset-1","track":"main","index":5,"src_in":31.2,"duration":2.4}
{"op":"add_clip","asset":"asset-3","track":"broll","start":6.0,"duration":2.5,"frame":{"x":0.05,"y":0.08,"w":0.9,"h":0.4}}
```

The first example puts a cut part back: the recording `asset-1` from 31.2 s for 2.4 s, as the sixth clip.

### add_item

Places a complete item on an existing track. Use a new `id` and put the body's fields next to `type`, `start` and `duration` inside `item`. Get track IDs from `veecut status --json`. Do not start a manual item ID with `look-`: applying a style replaces items with that prefix.

Use `veecut ops --file ops.json` for this example, or send the same array as `{"ops":[...]}` to the MCP `ops` tool:

```json
[
  {
    "op": "add_item", "track": "broll",
    "item": {
      "id": "paper-card", "type": "shape", "kind": "rect", "start": 4, "duration": 1.5,
      "frame": {"x": 0.2, "y": 0.3, "w": 0.6, "h": 0.35},
      "radius": 0.02, "fill": {"color": "#F2E6CB"},
      "motion": {"keys": [{"t": 0, "rotate": -8, "opacity": 0}, {"t": 0.2, "ease": "back"}]},
      "effects": [{"fx": "grain", "amount": 0.2, "size": 0.003, "seed": 11}],
      "blend": "multiply"
    }
  },
  {
    "op": "add_item", "track": "broll",
    "item": {
      "id": "warm-cut", "type": "adjust", "start": 6, "duration": 2,
      "effects": [{"fx": "tone", "amount": 0.3, "color": "#CC8A62"}],
      "motion": {"keys": [{"t": 0, "opacity": 0}, {"t": 0.3}]}
    }
  }
]
```

Overlay clips, shapes and non-Mega text can use `motion`, `effects` and `blend`. Main clips can use `motion` and `effects`. Text-track items and `mega` text can use `motion` only; captions and audio none of them.

Any item can have a `group`: items with the same name move, duplicate and delete together in Studio. Ops still change one item at a time, and a copy made with `duplicate` starts without a group.

- Shapes (`type: "shape"`) take `kind`: `rect`, `ellipse`, `line`, `arrow` (points right), `star`, `triangle`, `heart` or `bubble` (speech bubble). `frame` is `{"x":0,"y":0,"w":1,"h":1}` by default. For paint, use `fill: {"color":"#F2E6CB"}` or `fill: {"gradient":{"from":"#101820","to":"#F2E6CB","angle":90,"radial":false}}`. `stroke` is `{"color":"#101820","width":0.005}`. The stroke width and rectangle corner `radius` are fractions of canvas height.
  A `line` runs horizontally through the frame's center. `reveal` draws it left to right. On
  a `rect` or `ellipse`, `reveal` traces the stroke perimeter and wipes the fill left to right.
- Adjustment layers (`type: "adjust"`) apply effects to the picture beneath them. Omit `frame` to cover the full picture. They use normal blend and only the `opacity` channel of motion to set the mix. Shapes and adjustment layers go on Overlay tracks.
- `blend` takes `normal` (default), `multiply` (darken), `screen` (lighten), `add` (add channel values), `overlay` (multiply or screen based on the base picture), `darken`, `lighten`, `color_dodge`, `color_burn`, `hard_light`, `soft_light`, `difference`, `exclusion`, `hue`, `saturation`, `color` or `luminosity`.

#### Motion keys

`motion.keys` holds up to 64 keys sorted by resolved time with no duplicates. The pose holds before the first key and after the last. `motion.origin` is a pivot in the item box (`{"x":0.5,"y":0.5}` by default); `canvas_origin: true` puts that pivot in canvas coordinates instead.

| Key field | Meaning |
| --- | --- |
| `t` | Required. Seconds from item start. Negative values count back from item end. |
| `x`, `y` | Offsets as fractions of canvas width and height. Default `0`. |
| `scale`, `scale_x` | Uniform scale and extra horizontal scale. Both must be positive and default to `1`. |
| `rotate` | Rotation in degrees. Default `0`. |
| `opacity` | `0` to `1`; on adjustments, effect mix. Default `1`. |
| `reveal` | `0` to `1`: how much of a shape or text is shown, or progress of a left-to-right clip wipe. Default `1`. |
| `ease` | Interpolation from the previous key into this one: `linear`, `in`, `out` (default), `in_out` (cubic curves), `back` (overshoot), `expo` (exponential ease out), or `step` (hold, then jump). |

#### Effects

`effects` is an array of up to eight objects, run in order. Each takes an `fx` slug. `amount` defaults to `1` (range `0` to `1`); `size`, `speed` and `seed` default to `0`. Sizes are fractions of canvas height, and `0` is the default in the table; `speed` is in updates per second (up to `120`), and `0` is the default in the table or every frame. `seed` is an unsigned 32-bit integer for reproducible variation. Optional `color` is `#RRGGBB` or `#RRGGBBAA`. `veecut list effects` prints the names with their settings.

| `fx` | Parameters |
| --- | --- |
| `blur` | `amount` mixes in the blur; `size` sets the radius (up to `0.1`, default `0.01`). |
| `grain` | `amount` sets noise strength; `size` sets grain spacing (up to `0.05`, default `0.0015`); `speed` sets refresh rate; `seed` sets the pattern. |
| `tone` | `amount` mixes in a tint set by `color`. |
| `shake` | `amount` scales the jitter; `size` sets its offset (up to `0.1`, default `0.025`); `speed` sets refresh rate; `seed` sets the pattern. |
| `flicker` | `amount` sets exposure variation; `speed` sets refresh rate; `seed` sets the pattern. |
| `glow` | `amount` sets bloom strength; `size` sets the radius (up to `0.1`, default `0.02`); `color` tints the glow. |
| `rgb_split` | `amount` mixes in separated channels; `size` sets their offset (up to `0.1`, default `0.008`). |
| `scanlines` | `amount` sets contrast; `size` sets line pitch (up to `0.05`, default `0.006`). |
| `sketch` | `amount` mixes in edges and hatching; `size` sets line weight (up to `0.02`, default `0.003`); `speed` sets the rate of the line animation. |
| `posterize` | `amount` sets how far to reduce tonal levels; higher values leave fewer levels. |
| `vhs` | Old video tape; `speed` sets how often the noisy band rolls by each second (up to `2`, default `0.25`); `seed` sets the pattern. |
| `fisheye` | Bulges the middle like a very wide lens. |
| `mirror` | Reflects the left half onto the right half. |
| `zoom_blur` | Streaks outward from the center; `size` sets their length (up to `0.3`, default `0.08`). |
| `light_leak` | Colored light drifts across; `speed` sets passes per second (up to `2`, default `0.2`); `color` is warm orange without one; `seed` sets the pattern. |
| `dust` | Specks of an old film print; `size` sets the largest (up to `0.02`, default `0.004`); `speed` sets changes per second (default `12`); `seed` sets the pattern. |
| `duotone` | Navy shadows and highlights in `color` (cream without one). |
| `halftone` | Printed dots; `size` sets their spacing (up to `0.05`, default `0.012`). |
| `bars` | Bars at the top and bottom; `size` sets the height of each (up to `0.4`, default `0.12`); `color` is black without one. |
| `pulse` | Bumps larger on a beat; `speed` sets beats per second (up to `10`, default `2`). |
| `neon` | Glowing edges on a dark picture; `size` sets the glow (up to `0.05`, default `0.01`); `color` tints the edges. |
| `mosaic` | Square blocks; `size` sets the block (up to `0.2`, default `0.03`). |
| `vignette` | Darkens the corners. |
| `sharpen` | Makes edges crisper. |
| `smooth_skin` | Evens out blotches, pimples and shine on skin and leaves pores, eyes, lips, hair and the rest alone. `amount` `0.5` is natural. Put it on the clip, before other effects. |

### add_text

Adds on-screen text. Wrap words in `*asterisks*` to draw them in the accent color.

```json
{"op":"add_text","text":"3 *free* tools","start":4.0,"duration":2.5,"preset":"card"}
{"op":"add_text","text":"Maria Santos\nFounder","start":1.0,"duration":4.0,"preset":"lower_third","anim_in":"slide_up","anim_out":"fade"}
```

- `preset`: `hook` (big text in the first seconds), `title`, `card` (the default, a rounded card with a line or two), `lower_third` (name and role), `callout` (a label pointing at something), `counter` (a big number or step count like "STEP 2/5"), `label` (a small pill), `quote`, `list` (one line per `\n`, revealed one by one), `kinetic` (one or two words slammed full screen) and `cta` (end card). `lower_third` and `cta` come without a box behind the words; give `style.background` only when the user wants one. `card`, `callout`, `label` and `list` always draw one, so use `title` unless a box was asked for.
- Documentary presets, sized from NextPhase Editor V1's measurements: `keyword` (the stressed word, big white sans at 0.14 of the height that blurs in), `chapter` (a chapter name or proper title in italic serif, 0.126), `shock` (one word in red serif capitals, 0.163, once or twice a minute at most), `black_card` (a small word alone on a black frame) and `mega` (a huge red word at 0.52, drawn under the overlay tracks so a cut-out of the speaker stands in front of it; see `veecut cutout`).
- `marker` puts a terracotta highlight band behind dark text and wipes the band left to right over 0.35 s. `meter` draws a twelve-segment story-progress bar with an optional label; its fill follows the item's own start/end. It defaults to the top-left safe area.
- `plain` draws glyphs without a box, shadow or default animation, and respects an explicit `position` without a safe-area clamp.
- `anim_in` and `anim_out`: `none`, `fade`, `pop`, `slide_up`, `slide_down`, `slide_left`, `slide_right`, `typewriter`, `wipe`, `zoom_in`, `zoom_out`, `spin`, `blur`, `bounce`, `flip`. Without them each preset uses its default: `none` for `shock`, `black_card`, `mega`, `marker`, `meter` and `plain`, and `fade` for the rest. Marker and meter animate within the preset; the keyword's blur-in is also part of its look.
- `position`: the center of the text, like `{"x":0.5,"y":0.3}`. Better leave it out: the text goes to its preset's place inside the platform safe zones, or to the nearest place clear of the speaker's face, the captions and what else is on screen (`callout`, `meter`, `mega` and `black_card` stay). Captions stay where they are; they step aside only for a text you placed on them. When a text or picture you placed covers a face, the result names it and gives the op that moves it off.
- `style` overrides the preset: `font`, `size` (fraction of the height), `color`, `accent`, `background`, `stroke` (outline width as a fraction of the font size), `uppercase`, `align` (`left`, `center`, `right`), `tracking` (spacing between glyphs in em), `weight` (1 to 1000) and `shadow` (true or false; `plain` text shows `stroke` and `background` only when it is set). Colors are `#RRGGBB` or `#RRGGBBAA`.
- `track`: a text track id. Without it the text goes on the first text track.

### add_zoom

Zooms the main-track picture at a time. `scale` defaults to 1.12; 1.0 is no zoom. `ease` 0 is an instant punch-in; a number of seconds makes a smooth push. `focus` is the point to zoom toward in the source picture; without it the clip's focus (usually the face) is used. The zoom stops at the end of the clip it starts in.

```json
{"op":"add_zoom","at":9.5,"duration":2.0,"scale":1.15}
{"op":"add_zoom","at":20.0,"duration":4.0,"scale":1.08,"ease":1.5}
```

### set_speed

Plays a clip faster or slower, from 0.05 to 16. The clip keeps showing the same part of its file, so 2x makes it half as long and 0.5x twice as long.

```json
{"op":"set_speed","item":"clip-3","speed":2}
```

- On the main track everything after the clip moves along. Captions (each word), text, overlays, sounds and notes over the clip stay with the same moment of the picture; music and overlay footage keep their own speed and are cut or play on to fit. Transitions keep their length.
- A cut-out of the clip, its detached sound and a voice on its own track change speed over that clip too, so lips and captions still match. A longer voice clip is split at the cuts first.
- On another track only that clip changes. If it would run into the next item there, the op is refused and says where.
- A picture has no speed; `trim` it.

### patch

A JSON merge patch on one item: the fields you give replace the old ones, and a list replaces the whole list. Item fields are `start` (not on the main track), `duration`, the fields of its body and supported `motion`, `effects` and `blend` fields. See [`add_item`](#add_item) for track restrictions.

```json
{"op":"patch","item":"clip-3","patch":{"volume":0.5}}
{"op":"patch","item":"clip-3","patch":{"zooms":[]}}
{"op":"patch","item":"text-1","patch":{"text":"Stop editing *by hand*"}}
{"op":"patch","item":"clip-9","patch":{"fade_out":0.8}}
{"op":"patch","item":"cap-4","patch":{"words":"What the caption should say"}}
```

Plain text in `words` of a caption is spread over the time the caption has.

Clip fields: `asset` and `src_in` (swap the file under a clip), `speed` (the clip covers `duration * speed` seconds of source), `volume`, `muted`, `opacity`, `fit` (`cover` fills and crops around `focus`, `contain` shows the whole picture), `focus` (`{"x":..,"y":..}`), `zooms`, `frame`, `radius`, `fade_in`, `fade_out` (seconds), `transition`, `ken_burns` (`{"from_scale":1.0,"to_scale":1.1}` plus optional `from_focus` and `to_focus`), `duck`, `grade`, `mask` and [the ones below](#more-clip-fields). `null` removes an optional field: `{"grade":null}`, `{"transition":null}`.

`transition` is how a clip comes in: `{"kind":"negative","duration":0.133}`. On the main track it plays from the previous clip; on an overlay track it is how the clip enters over the picture below. Only `crossfade` overlaps two main clips: the one before goes on under the next with what its file holds after the cut, so no clip, caption or sound moves. The other kinds are cut effects and `duration` is the effect's length. Lengths are frames divided by the fps. The cut-effect lengths below, down to `whip`, are NextPhase Editor V1's measurements at 30 fps. From `fade_white` on, the cut is in the middle of the length, and the clip that is not playing is held still there; between clips too short for it, the transition is shortened. `veecut list transitions` prints this list:

| Kind | What it does | Usual length |
| --- | --- | --- |
| `crossfade` | blends from the previous clip; on an overlay, fades the clip in | 0.5 s in Studio |
| `dip` | dips through black | 0.5 s in Studio |
| `flash` | a quick white flash; on an overlay, a white box the size of its frame | 1 frame (0.033) |
| `negative` | inverted frames on both sides of the cut, for a chapter or a hard turn | 4 frames (0.133), 2 out and 2 in |
| `glitch` | a datamosh of sliced, colour-split blocks landing on the clip | 4 frames (0.133) |
| `tiles` | a 3x3 grid whose panes switch to the clip one per frame, each a white box first | 9 frames (0.3) |
| `focus` | the clip opens out of focus and racks sharp | 9 frames (0.3) |
| `whip` | the previous picture zooms out faster and faster, then the clip cuts in | 4 frames (0.133) |
| `pixelate` | incoming picture resolves from large blocks to sharp in six steps | 0.4 s |
| `fade_white` | dips through white; on an overlay, the clip comes out of white | 0.5 s |
| `blur` | the previous picture melts out of focus and the clip sharpens out of it | 0.5 s |
| `slide_left`, `slide_right`, `slide_up`, `slide_down` | the clip pushes the previous picture out in that direction; on an overlay, it slides in inside its frame | 0.4 s |
| `wipe`, `circle`, `split` | the clip is uncovered by an edge from left to right, a growing circle, or a gap opening in the middle | 0.5 s |
| `zoom_in`, `zoom_out` | the camera rushes into, or pulls back out of, the previous picture | 0.4 s |
| `spin` | the picture whirls around once | 0.5 s |
| `shake` | the camera jolts on the cut | 0.4 s |
| `light_leak` | warm light floods the cut | 0.6 s |

Studio fills in these lengths when you pick a kind, capped at the clip's length. In ops, `duration` is required.

`grade` re-colours one clip's own picture before it is composited; the project look still applies on top. The speaker's camera normally has none.

```json
{"op":"patch","item":"clip-12","patch":{"grade":{"look":"teal","halftone":0.22,"vignette":0.25}}}
{"op":"patch","item":"clip-12","patch":{"grade":{"look":"natural","recolor":{"from":0,"to":30,"target":120}}}}
```

- `look`: `natural` (a little contrast and colour push), `teal` (teal shadows, cream highlights; places and buildings), `mono` (hard black and white; documents, prices, archive), `soft_mono` (lifted blacks and gentle monochrome contrast for editorial footage), `warm` (amber and sepia; fire, money, history), `cold` (steel blue; technology, night, distance) or `invert` (a negative, for flashes).
- `halftone` (0 to 1): a printed dot screen in the shadows, so stock stills look less like stock.
- `vignette` (0 to 1): darker toward the edges.
- `pixelate`: block size as a fraction of the canvas height, 0 off; try `0.012` for an arcade look.
- `recolor`: turns one band of hues into another, in degrees from 0 to 360 (0 red, 120 green, 240 blue). `from` above `to` wraps through red.

`mask` tells the person in a clip from the background along a mask video: `{"asset":"asset-9","offset":12.4,"outline":0.006,"blur":0}`. `veecut do blur_background`, `veecut do remove_background` and `veecut cutout` make it; do not write one by hand. The mask is as bright as a pixel is the person's, and `offset` is the source time where the mask video starts. With `blur` at 0 the background is gone; above 0 it stays and is blurred, barely at 0.1 and to nothing but its colors at 1. Patch `{"mask":{...,"blur":0.7}}` with the other fields as they are to change it at once, or `{"mask":null}` to show the clip as it was filmed. `outline` (0 to 0.05 of the canvas height) draws a white sticker edge around a person without a background. A cut-out made by `veecut cutout` is a clip of its own on the `Cut-out` track: delete that to remove it.

#### More clip fields

Each is optional. `null` takes it off, and fields left out of an object keep the value shown.

| Field | What it does |
| --- | --- |
| `turn` | Quarter turns to the right, 0 to 3, for footage filmed on its side. `motion` turns by any angle, but after the crop. |
| `flip_x`, `flip_y` | `true` mirrors left and right, or turns the picture upside down. |
| `crop` | The part of the source picture to use, in source fractions: `{"x":0.1,"y":0,"w":0.8,"h":1}`. At least 0.05 wide and high. |
| `tune` | This clip's own color: `brightness`, `contrast`, `saturation`, `temperature`, `tint`, `highlights` and `shadows` from -1 to 1, `sharpen` and `fade` from 0 to 1. All `0`. |
| `filter` | `{"look":"golden","amount":1}`. Looks: `clean`, `bright`, `golden`, `sunset`, `rosy`, `peach`, `mint`, `ocean`, `arctic`, `forest`, `film`, `faded`, `vintage`, `nineties`, `noir`, `silver`, `drama`, `cinema`, `night`, `pastel`, or `{"lut":{"asset":"asset-9"}}` for a `.cube` file. |
| `shape` | Cuts the clip to a shape: `{"kind":"circle","center":{"x":0.5,"y":0.5},"width":0.8,"height":0.8,"rotate":0,"feather":0,"invert":false}`, in fractions of the clip's own box. Kinds: `circle`, `rect`, `band`, `half`, `heart`, `star`. |
| `key` | Green screen: `{"color":"#00B140","similarity":0.4,"smooth":0.1,"spill":0.5}`, each 0 to 1. |
| `over_still` | With `crossfade` on the main track: `true` when what the previous clip's file holds after the cut was cut out. That clip then stands still on its last picture while the two blend, and is silent. VeeCut sets it when you patch `transition` alone. A patch that also has `over_still` is taken as it is written, and then you have to make the clip before it longer yourself. |
| `heard` | `true` plays an overlay clip's own sound. Overlay tracks only; other clips always play theirs. |
| `clean` | Voice clean-up for this clip, 0 (off) to 1; 0.7 suits most recordings. Stronger than `/audio/voice_cleanup`, which the clip follows without it. For speech only: it also takes music, applause and engines away. |
| `voice` | Voice effect: `deep`, `high`, `robot`, `phone`, `megaphone`, `radio`, `echo`, `cave` or `underwater`. |
| `anim` | `{"enter":"none","exit":"none","repeat":"none","seconds":0.5,"loop_seconds":1.2}`. `enter` and `exit` take the text animations, `repeat` takes `pulse`, `float`, `wiggle`, `spin`, `blink` or `shake`. |

Text fields: `text`, `preset`, `style`, `position`, `anim_in`, `anim_out`, `anim_loop` (a `repeat` value from the table above) and `anim_secs` (seconds coming in and leaving each take, 0.1 to 3; 0.3 without it). Text with `motion` keys plays its animations only when `anim_secs` is set.

Use [`set_speed`](#set_speed) to change a clip's speed. A patch of `speed` alone keeps the clip's length, so the clip covers more or less of the source and nothing else moves; it is refused when the file is too short for that.

### set

Sets any project value by JSON pointer. The parent must exist; `-` at the end of a path appends to a list.

```json
{"op":"set","path":"/captions/position","value":0.3}
{"op":"set","path":"/look/preset","value":"warm"}
```

### add_marker

Pins a note to a moment. `veecut note "..." --at T` does the same from the command line.

```json
{"op":"add_marker","at":14.0,"note":"swap this shot"}
```

### add_track

Adds a track on top of the others. Kinds: `overlay`, `text`, `captions`, `audio`. A project has exactly one `main` track.

```json
{"op":"add_track","kind":"overlay","name":"Screenshots"}
```

## Common `set` paths

Captions (`/captions/...`, one style for every caption page):

| Path | Values |
| --- | --- |
| `/captions/mode` | `word_pop`, `highlight`, `pills`, `subtitle`, `reveal` (small words appear one by one in their final places as they are said; the documentary look), `off` |
| `/captions/size` | fraction of the height; 0.035 small, 0.045 medium, 0.06 large |
| `/captions/position` | vertical center as a fraction of the height; 0.25 upper third, 0.5 middle, 0.75 lower third. A page that would cover a face or a title moves to a free place |
| `/captions/fixed` | `true` keeps every page at `position`, also over a face or a title: only when the user wants the captions exactly there |
| `/captions/color` | text color, `#RRGGBB` |
| `/captions/highlight` | color of the spoken word or key words and pills |
| `/captions/stroke` | outline width as a fraction of the font size; 0 turns it off (default 0.12) |
| `/captions/shadow` | `true` or `false` |
| `/captions/boxed` | `true` puts every caption in one dark box with a thin light edge |
| `/captions/ink_on_light` | `true` turns white or off-white captions into dark ink on light pictures. Where something dark lies behind them too, they stay white with an outline. Custom colours and mixed highlights keep their colours. |
| `/captions/uppercase` | `true` or `false` |
| `/captions/font` | a family from `veecut fonts` |
| `/captions/max_words` | most words on screen at once (default 3) |
| `/captions/max_chars` | most characters per line (default 20) |

After changing `max_words` or `max_chars`, run `veecut captions --rebuild` so the pages are grouped again. `veecut captions --mode pills` changes the mode in one step. Captions, `hook`, `title`, `quote`, `counter` and `kinetic` text are readable on any footage through their outline. Text whose `stroke` is under 0.08, or whose color is close to the dark outline, gets a dark or light outline where the footage would make it hard to read, never a box. VeeCut never changes the colors the user picked.

Look (`/look/...`): `preset` is `natural`, `warm`, `cool`, `black_white`, `teal_orange`, `vivid` or `matte`. The adjustments `brightness`, `contrast`, `saturation` and `temperature` run from -1 to 1, and `vignette` from 0 to 1. They add to what the preset does. `/look/filter` puts a [filter](#more-clip-fields) on the whole edit.

Audio (`/audio/...`): `target_lufs` (default -14, which suits Reels, TikTok, YouTube and Facebook), `true_peak_db` (default -1.0), `duck_db` (how many dB ducked music drops under speech, default 12) and `voice_cleanup` (`true` adds a high-pass and gentle noise reduction on the voice; for a noisy recording set `clean` on its clips instead).

Canvas (`/canvas/...`): `width`, `height` (even numbers from 16 to 8192), `fps`, `background` and `backdrop`, which replaces the background color behind a picture that does not fill the canvas: `{"blur":{"amount":0.6}}` (the picture itself, blurred), `{"image":{"asset":"asset-4"}}` or `{"gradient":{"from":"#101820","to":"#F2E6CB","angle":90}}`. To render another shape once, use `veecut render --aspect 9:16` (or `16:9`, `4:5`, `1:1`) instead; text and captions re-place themselves. To change the project itself, set both sides in one array:

```json
[{"op":"set","path":"/canvas/width","value":1080},{"op":"set","path":"/canvas/height","value":1350}]
```

Tracks (`/tracks/N/...`): `muted`, `hidden` and `locked` (Studio leaves its items alone; ops still work), where N is the track's place in the `tracks` list of `veecut status --json`, counting from 0.

## Making another version

To change a project for another platform or shape without losing the original, run `veecut copy --name "NAME"` (MCP `copy_project`) and edit the printed slug with `-p SLUG`. Media is shared, not duplicated.

For an older editor that reads project formats 1 to 3, run `veecut copy --for-v3 -p SLUG` (MCP `copy_project` with `for_v3: true`). Only this new copy omits per-part style source history. Keep the original for future changes.

## Bringing in a new file

`veecut add FILE... [--role ROLE]` brings files into the project and prints their asset ids. FILE is a path or the name of a file in `inbox/`. Roles are `source`, `broll`, `music`, `sfx`, `voice`, `image` and `logo`; without `--role` a video becomes `broll`, a picture `image` and a sound `music` (`sfx` when it is shorter than 3 s). Give a narration `--role voice`.

Music is on the timeline at once, as in the recipes and in Studio: under the whole edit in place of the music there, faded in and out, repeated to the end of the video, and lower while someone speaks. Everything else is placed with `add_clip`:

```
veecut add inbox/street.mp4 --json
veecut ops '{"op":"add_clip","asset":"asset-9","track":"broll","start":6.0,"duration":2.5}'
```

Use the id that `veecut add` printed, not `asset-9`.

Never copy, move or convert files in `inbox/` to do this; the project points at them where they are.

Found footage comes in with `veecut fetch` instead, which also records its source and licence. See `reference/sourcing.md`.

When `veecut status` marks an asset MISSING (the file was moved or renamed), run `veecut relink --dry-run`, then `veecut relink` (add `--in DIR` for a folder outside the workspace). If two files fit, ask which one and use `veecut relink --asset ID --file PATH`. Do not edit asset paths with `set` ops.

## Sources and rights

`/sources` holds the provenance of every found file, keyed by asset id: `url`, `title`, `author`, `license`, `license_url`, `credit`, `provider`, `flag`, `flag_reason`, `approved` and `retrieved`. `veecut fetch` and the documentary recipe fill it in; `veecut sources` lists it. A final render refuses any flagged source the edit uses that is not `approved`.

Ops cannot approve: any op that sets `approved` to true, changes `flag` or `flag_reason`, deletes or replaces a source record, or replaces `/sources` or the whole project is refused. Approval is the user's decision. When they have checked a file's rights, ask them to press Approve in Studio's Media > Credits or run `veecut sources --approve ASSET` themselves in a terminal. To flag a file, use `veecut sources --flag ASSET --reason TEXT`.

## Notes and the ops that fix them

Look up ids with `veecut status --json` and times with `veecut transcript --json`. For phrase cuts, use `transcript-search` and `cut-phrase` instead of timestamp arithmetic.

| The user says | Do this |
| --- | --- |
| "Faster", "tighter", "bilisan mo" | Cut the pauses they mean with `cut_range`. For the whole video, also save a rule and run `veecut style set pace tight` so the next edit cuts every pause. Never speed up the voice. |
| "Cut 0:05 to 0:07", "tanggalin mo yung 0:05 hanggang 0:07" | `{"op":"cut_range","from":5,"to":7}` |
| "Cut the part where I say 'PHRASE'" | `veecut transcript-search "PHRASE" --json`, then `veecut cut-phrase "PHRASE"`. For repeated wording, ask which match and pass `--occurrence N`. |
| "Bigger captions", "lakihan mo yung captions" | `veecut do "bigger captions"`: every page gets bigger, in one size that the longest words still fit. For a size the user names, `{"op":"set","path":"/captions/size","value":0.06}`; a page with a word too long for it gets smaller by itself, and the result says how many did |
| "Captions higher", "itaas mo yung captions" | `{"op":"set","path":"/captions/position","value":0.25}`. A smaller number is higher. |
| "Captions cover my face" | Check the affected time with `veecut frame --at T`, which prints where that page is drawn. A lower requested position may be clamped by the safe area. Reduce caption size or words per page if needed; use an upper slot only when clear of both the face and hook. Check again before claiming the face is clear. |
| "Change the hook" | Find the text item with preset `hook` and `{"op":"patch","item":"text-1","patch":{"text":"New *hook* line"}}`. |
| "No hook" | `{"op":"delete","item":"text-1"}` (the hook's id) |
| "Music too loud", "hinaan mo yung music" | Patch every item on the `music` track, for example `{"op":"patch","item":"clip-30","patch":{"volume":0.18}}`. For more dip only under speech, `{"op":"set","path":"/audio/duck_db","value":18}`. |
| "No music" | `{"op":"set","path":"/tracks/4/muted","value":true}` after checking that track 4 is `music` |
| "Add text here" | `{"op":"add_text","text":"...","start":12.0,"duration":2.5,"preset":"card"}` |
| "Add this music", "Change the music" | `veecut add song.mp3 --role music` |
| "Put B-roll here", "lagyan mo ng b-roll dito" | `veecut add FILE`, then `{"op":"add_clip","asset":"ID","track":"broll","start":12.0,"duration":2.5}` with the printed id |
| "Zoom in on this" | `{"op":"add_zoom","at":12.0,"duration":2.0,"scale":1.15}` |
| "Remove the zoom" | Patch the clip at that time: `{"op":"patch","item":"clip-6","patch":{"zooms":[]}}` |
| "Speed this part up", "slow motion here" | `{"op":"set_speed","item":"clip-6","speed":2}`, or `0.5` for slow motion. `split` first when it is only part of a clip. |
| "Warmer", "mas warm" | `{"op":"set","path":"/look/preset","value":"warm"}`, or a lighter touch: `{"op":"set","path":"/look/temperature","value":0.2}` |
| "Black and white" | `{"op":"set","path":"/look/preset","value":"black_white"}` |
| "No captions" | `veecut captions --mode off` |
| "Different caption style" | `veecut captions --mode word_pop` (or `highlight`, `pills`, `subtitle`) |
| "You cut off my word" | Trim the clip before that cut outward by a little: `{"op":"trim","item":"clip-4","end":12.6}` (its old end plus about 0.1 s) |
| "Put back the part you cut" | `add_clip` with the source time from `veecut transcript` (see the add_clip example) |
| "Vertical version" | `veecut render --aspect 9:16` |
| "Horizontal version" | `veecut render --aspect 16:9` |
| "I want to finish it in Resolve / Final Cut" | `veecut handoff`. Tell the user which file to import and what stays in VeeCut (`left_out`). |
| "Translate the captions", "lagyan mo ng English subtitles" | `veecut transcript --srt` prints them. Translate only the text lines, keep every number and time, save the result as a file and run `veecut captions --import FILE`. For a second line under the captions add `--second`; then you may join lines so that each is a whole phrase. In MCP, `transcript` with `srt` and `captions` with `import` set to the translated text |
| "Caption this edit" (made by hand, no transcript yet) | `veecut captions --rebuild`. It listens to the edit first, which can take minutes. |
| "Undo that", "ibalik mo" | `veecut undo` |
| "Wrong picture here" (documentary) | `veecut find "IDEA"`, look at the contact sheet, `veecut fetch N`, then patch the B-roll clip at that time: `{"op":"patch","item":"clip-12","patch":{"asset":"asset-15","src_in":0}}`. Keep the clip; delete it only when they want their face there. |
| "Black and white on this picture" | `{"op":"patch","item":"clip-12","patch":{"grade":{"look":"mono"}}}`; `{"grade":null}` for no grade |
| "Different transition here" | `{"op":"patch","item":"clip-12","patch":{"transition":{"kind":"tiles","duration":0.3}}}`; `{"transition":null}` for a plain cut |
| "Move that word", "remove that word" | `move` or `delete` the text item, and do the same to its tick on the `sfx` track |
| "Big red word behind me" | `veecut cutout --at T --dur D --mega WORD` inside one main-track clip |
| "Keep the music under the punchline", "fewer clicks" | See Common notes in `workflows/documentary.md` |
| "This file is fine, I checked it" | Ask them to approve that asset in Studio's Media > Credits or run `veecut sources --approve ASSET` in their own terminal; you cannot approve it |

After ops from Studio, check a frame if needed, answer briefly and stop. Render or open a video only when the note asks for one. Outside Studio, run `veecut render` for the next draft.
