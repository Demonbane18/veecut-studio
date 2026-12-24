# Skills and native look packs

A skill is a folder containing `SKILL.md` with frontmatter `name` and `description`. Its instructions can guide an agent without changing VeeCut. An optional `veecut.toml` lets VeeCut apply the style through its own renderer. Imported scripts remain files for inspection: VeeCut never runs them.

`veecut init` installs and refreshes the core `veecut` skill and four MIT looks in both `.agents/skills/` and `.claude/skills/`. `veecut-arcade` uses pixel graphics and game sounds. `veecut-editorial` uses soft monochrome footage, coral highlights and whip cuts. `veecut-skylight` gives vertical podcasts lowercase captions and focus-in cuts. `veecut-graphite` uses white phrases, red script and speech-timed graph-paper cards in portrait. Built-ins cannot be removed.

## Turn any skill into a native look

1. Ask the user to import it through Studio's Manage skills window or `veecut skills add SOURCE`. Sources include a folder, ZIP, tar.gz, GitHub repo, Google Drive file or public folder link (the folder must hold exactly one ZIP or tar.gz) and HTTPS archive. The first-party add-ons are `veecut:archive-cutout` and `veecut:eyeshine`. Installing outside content is a human action; MCP has no add tool.
2. Read the installed `SKILL.md` and relevant reference files. Identify its colours, typography, timing, motion, sound and layout. Check the licence notes before reusing files. Importing a skill grants no rights to its art, code, fonts, music or sound files. When no licence is present, keep it for personal inspection and do not redistribute it.
3. Map the style to the fields below. Write fresh instructions and look values. Use bundled fonts and synthesized kit sounds where possible. If a skill needs an effect VeeCut does not have, explain that limit; do not invent a field or run the skill's scripts. Import an authorised finished clip through the normal asset flow when needed.
4. Put `veecut.toml` beside `SKILL.md`. Relative font and audio files must stay inside that folder. Use upstream fonts with their licence files, never fonts taken from an unlicensed pack. VeeCut does not execute shell commands or download media from TOML.
5. Run `veecut skills check NAME`. Fix every parse, reference or font error. Run `veecut skills apply NAME -p PROJECT`, then `veecut frame -p PROJECT --at T` at representative moments. Check narrow frames, captions over faces, entrances and cuts. Applying saves one undo step. In Studio, export only when asked.
6. Iterate using the same file and commands. Reapplying a full look removes the previous look's generated overlays and audio before adding replacements. Ordinary text and manually added sound remain. The `look-` item ID prefix is reserved for generated look items; do not assign it to manual items.

List local skills with `veecut skills list --installed`. For example, `veecut skills list --installed --only music --query "news" --mixes` finds saved mixes that include music and mention “news” in their name or description. MCP: `skills_installed` with `{"only":"music","query":"news","mixes":true}`. Each filter is optional. All search words must match, ignoring case. Omit `mixes` to include full styles. A filtered list does not apply anything. If the user wants only the music, also pass `only: "music"` to `skills_apply`.

`skills check` reports the registry ID (such as `builtin/veecut-arcade` or `local/my-look`), a digest of the installed files, the sections the look declares (`canvas`, `look`, `captions`, `text`, `clips`, `transitions`, `overlays`, `music`, `sfx`), the manifest, slots, capabilities, kinds, fonts and licence notes. `skills remove NAME` removes added or own skills; `skills update` brings added sources and catalog installs up to date: GitHub is asked once per repository, an unchanged source is not copied again, and a skill you changed is kept (remove it and add it again to take the new version). Both are the user's to run, like `skills add` and `skills install`.

## Save this project's look

A reusable mix has `parts_only: true` and lists its `sections`. For a pack marked `needs_check`, run `skills_check` before using it. In Studio, **Saved mixes** filters to mixes and **Parts** compares one part across packs. Studio refreshes after an agent run. Use **Manage skills > Refresh installed** for changes made elsewhere.

To reuse specific parts without changing the next edit’s other styles, run `veecut skills new my-mix --from-project --only captions,music -p PROJECT` or call `skills_new` with `{"name":"my-mix","project":"PROJECT","from_project":true,"only":["captions","music"]}`. Pick only parts the edit has. `canvas` saves the background, not the frame size. `overlays` includes the words of fixed style overlays, so check them first. Music and sound effects use the original kit rules from the verified source packs, not hand-placed files or later volume edits. If a pack changed or went missing, restore it or leave that sound part out. No footage, sound files, transcript or font files are bundled. `skills_apply` on a saved mix changes just those parts in one undo step. Older editors that lack `parts_only` refuse the mix.

Run `veecut skills new my-look --description "My editing style" --from-project -p PROJECT`. It creates both skill copies with `SKILL.md` and a captured `veecut.toml`; existing names are refused. Edit the primary copy under `.agents/skills/my-look/`, then check and apply it. If agents also use the Claude copy, keep its files in sync.

Capture keeps caption settings, the global look, canvas background, existing text style overrides, look-generated overlays, the first eligible visual clip's grade/motion/fit and the main-track transition pattern. Ordinary story text is not copied into overlays. A captured overlay ending with the project keeps an open end so it follows the next project's duration. Capture omits external fonts and audio references because their files may live outside the new skill; copy authorised files into the new folder and add those refs yourself. Clip motion is captured as the nearest `hold`, `push` or `glide`, not its exact camera path.

For a blank pack, use `veecut skills new my-look --description "When to use this look"`. Fill in its generated schema-2 template and instructions, then use the same check/apply/frame loop. MCP equivalents are `skills_installed`, `skills_check`, `skills_new` (with `from_project`) and `skills_apply`; `edit` accepts `skill`.

## Fields shared by schemas 1 and 2

Keys are case sensitive. Unknown top-level fields are errors. All fields except `schema` are optional. TOML omits absent options; do not write `null`. Times are seconds; positions and sizes are fractions of the canvas. Colours are `#RRGGBB` or `#RRGGBBAA`.

| Field | Meaning |
| --- | --- |
| `schema` | Required integer: `1` or `2`. New packs use `2`. |
| `kinds` | List of suitable recipe kinds: `talking_head_short`, `talking_head_long`, `tutorial`, `podcast`, `clips`, `vlog`, `explainer`, `promo`, `music_video`, `documentary`. Studio uses the first as its initial kind. |
| `aspect` | `9:16`, `16:9`, `4:5` or `1:1`. Omit to keep the canvas size. |
| `background` | Canvas colour. |
| `[captions]` | Patch any caption field: `mode`, `font`, `size`, `color`, `highlight`, `stroke`, `shadow`, `boxed`, `ink_on_light`, `uppercase`, `position`, `max_words`, `max_chars`. Unspecified values stay unchanged. |
| `[look]` | Whole-frame look: `preset`, `brightness`, `contrast`, `saturation`, `temperature`, `vignette`. Fine adjustments are -1..1, vignette 0..1. Presets: `natural`, `warm`, `cool`, `black_white`, `teal_orange`, `vivid`, `matte`. `filter = { look = "golden", amount = 0.6 }` adds a built-in filter. Set on the whole frame, including text; prefer clip grades when accents should keep their colour. |
| `[text.PRESET]` | Style overrides for every current item of that preset, including static overlays. Fields: `font`, `size`, `color`, `accent`, `background`, `stroke`, `uppercase`, `align`, `tracking`, `weight`. `align` is `left`, `center` or `right`; `tracking` is in em; `stroke` is a fraction of font size. Items added later keep preset defaults until reapply. |
| `[clips]` | `motion` = `hold`, `push` or `glide`; `fit` = `cover` or `contain`. Affects images and B-roll, not the speaker's own camera. In schema 2, `still_motions = ["hold", "push", "glide"]` cycles moves only on still images. |
| `[clips.grade]` | `look` = a TreatLook below; `pixelate` = block size as a fraction of canvas height (0 off, 0..1, try 0.012); `halftone` and `vignette` = 0..1; optional `recolor = { from = 0, to = 30, target = 120 }` uses hue degrees, with wrapped ranges allowed. |
| `[transitions]` | Required within this table: `kind`, positive `duration`; `every` defaults to 1 and must be at least 1. Applies at each Nth main-track cut. Other cuts retain their current transitions. Only `crossfade` overlaps clips. |
| `[[overlays]]` | Repeated text decoration: required `preset`; optional `text` (default empty), `position = { x = 0.5, y = 0.3 }`, `start` (default 0), `end` (omitted means project end), `anim_in`, `anim_out`. Require 0 <= start < end. Use `[overlays.style]` for the same text style fields; these override `[text.PRESET]` for this item. |
| `[sound]` | `text` cue at text entrances, `cut` cue at main-track cuts, `music` looping bed; each is `kit:SLUG` or a relative file such as `sounds/pop.wav`. Optional `music_db` is gain in dB; omitted gain uses the existing under-voice bed rule. Beds fade in/out over 1.5 s. |
| `fonts` | List of relative `.ttf`/`.otf` paths. Empty or omitted scans `fonts/`. Include the upstream licence. Refer to the font's family name, not its filename, in styles. Fonts are registered on the project and loaded for preview, measurement and export. |

Caption modes: `word_pop`, `highlight`, `pills`, `subtitle`, `reveal`, `off`. `size` is a fraction of height; `stroke` is a fraction of font size; `position` is vertical (0 top, 1 bottom). `ink_on_light` adapts reveal text to light footage. `shadow`, `boxed` and `uppercase` are booleans.

Every TextPreset: `hook`, `title`, `card`, `lower_third`, `callout`, `counter`, `label`, `quote`, `list`, `kinetic`, `cta`, `keyword`, `chapter`, `shock`, `black_card`, `mega`, `marker`, `meter`, `plain`. Use `*words*` in text for the accent colour. `mega` renders behind overlay clips. `marker` wipes its translucent band left to right in 0.35 s. `meter` fills twelve segments over its item's duration, with an optional label; omit `end` for a whole-story bar. `plain` draws the glyphs without preset decoration or animation.

Every TreatLook: `natural`, `teal`, `mono`, `soft_mono`, `warm`, `cold`, `invert`. `soft_mono` lifts blacks with gentle contrast. These are per-clip treatments, distinct from the whole-frame `[look].preset` list.

Every TransitionKind: `crossfade`, `dip`, `flash`, `negative`, `glitch`, `tiles`, `focus`, `whip`, `pixelate`, `fade_white`, `blur`, `slide_left`, `slide_right`, `slide_up`, `slide_down`, `wipe`, `circle`, `split`, `zoom_in`, `zoom_out`, `spin`, `shake`, `light_leak`. `veecut list transitions` says what each does and how long it usually takes. Pixelate resolves incoming blocks to sharp in six steps; start with 0.4 s. Whip and pixelate keep hard-cut timing.

Every Anim: `none`, `fade`, `pop`, `slide_up`, `slide_down`, `slide_left`, `slide_right`, `typewriter`, `wipe`. Omitted animations use each preset's defaults: `none` for `shock`, `black_card`, `mega`, `marker`, `meter`; `fade` otherwise.

Every kit slug: `click`, `tick`, `pane_click`, `swish`, `glitch`, `riser`, `sub_tone`, `sub_boom`, `impact`, `hit`, `outro`, `chiptune`, `coin`, `blip`, `tonal_pop`, `shimmer`, `forest_night`, `heart_thud`, `breath_in`, `breath_out`, `twig_snap`, `calm`. Slugs use underscores, unlike some WAV filenames. See `reference/sound.md` for levels, timing and voice safety. Keep cues sparse when words become hard to hear.

## Schema 2 templates

`[pack]` holds optional `name`, `version`, `author`, `license`, `genre`, `tags`, `preview`, `credits` and `requires`. `requires` lists the capability IDs the pack uses, so an older VeeCut says it needs an update instead of failing to read the pack: `motion`, `shape`, `adjust`, `blend`, `plain_text`, `triggers`, `trigger_timing` (`min_word` or `end_before`), `trigger_phase`, `slots`, `words.content`, `fx.<effect>`, `text.marker`, `text.meter`, `grade.soft_mono`, `grade.pixelate`, `transition.<kind>`, `filter` (`[look.filter]` with a built-in `look`), `blend.<mode>`, `shape.<kind>` and `anim.<name>` for the ones after `overlay`, `line` and `wipe` in [the Editor API](editor-api.md#add_item), and `kit.<sound>` for `chiptune`, `coin`, `blip`, `tonal_pop`, `shimmer`, `forest_night`, `heart_thud`, `breath_in`, `breath_out` and `twig_snap`. `veecut skills new` writes it, and `skills check` lists any left out.

| Field | Meaning |
| --- | --- |
| `[vars]` | String defaults for tokens such as `{ink}`. Override with `--set ink='#EEEEEE'`. |
| `[slots.NAME]` | `kind` is `image`, `images`, `text` or `words`; `hint` explains what to supply. Image slots default to project pictures in asset order. `images` takes one picture per firing and cycles back to the first picture when exhausted (`on_empty = "reuse"`, the default). Set `on_empty = "skip"` to omit only layers using the slot once it runs out. `image` reuses one picture. Supply `--slot NAME=asset-id,path/to/image.png`. Relative image paths start at the current directory in the CLI and at the project folder over MCP. |
| `[motions.NAME]` | `keys` contain `t`, `x`, `y`, `scale`, `scale_x`, `rotate`, `opacity`, `reveal` and `ease`. Only `t` is required. Negative `t` counts back from the item end. `origin` defaults to the item's center; `canvas_origin = true` uses canvas coordinates. |
| `[templates.NAME]` | `span` is seconds, `word`, `phrase`, `sentence` or `to_next`. `track` reuses an overlay track by name or ID. If missing, VeeCut creates it with that name and uses it as the ID when available. Layers draw in listed order within each firing. |
| `[[templates.NAME.layers]]` | `type` is `clip`, `text`, `shape` or `adjust`, followed by that item's fields. Rectangles can use `[x, y, w, h]`. `at` and `end` offset the layer within the span. `each = "word"` copies the layer at each spoken onset within the span. `stagger` adds a delay per copy, or per firing for a layer without `each`. `motion` is a name or an inline table; `effects` and `blend` apply per item. |
| `[[triggers]]` | References a `template`. `on` is `start`, `end`, `word`, `keyword`, `phrase`, `sentence`, `cut`, `beat`, `interval` or `marker`. `interval` needs positive `seconds`. `end` anchors the span before its firing. |
| Trigger filters | `words` is `all`, `emphasis`, `content`, `rest`, `numbers`, a list or a text/words slot name. `keyword` defaults to `emphasis`, which ignores common English function words and words shorter than `min_word` (seconds, default 0.25). `content` is every spoken word that passes the same function-word and `min_word` checks, emphasised or not; use it when a style needs a steady cadence of meaningful words. `every` samples from the first match. `offset` shifts firings in seconds, `min_gap` spaces them, `limit` is one per `phrase` or `sentence`, and `max` caps the trigger. `end_before` sets the minimum time from a shifted firing to project end. With `phase` (requires `trigger_phase`), `every` and zero-based `phase` select from the events that already passed the timing and group limits. Give rotating triggers the same filters and a different phase from 0 to `every - 1`. |
| Template sound | `sound = { ref = "sounds/pop.wav", gain_db = -4 }`, or use `kit:SLUG`. Use a list of refs to rotate sounds. Gain is relative to the voice level; the cue's loudest sample lands at the firing. |

Use `{word}`, `{phrase}`, `{sentence}`, `{n}` (1-based firing number), a variable or a slot name inside a layer string. `{word}` strips leading and trailing punctuation but keeps inner apostrophes and hyphens. `{phrase}` (one caption page) and `{sentence}` keep their punctuation. Unknown tokens fail at load. For a clip, `asset = "{pictures}"` reads the selected project picture; other asset strings must resolve to a file inside the pack.

Shape kinds, blend modes and effect slugs are the ones [`add_item`](editor-api.md#add_item) takes. A shape can use `fill = "#RRGGBB"` or a `gradient` table under `fill`; `stroke` takes `color` and `width`. An `adjust` layer applies effects to the picture beneath it.

Easing: `linear`, `in`, `out`, `in_out`, `back`, `expo`, `step`. Effect records use `fx`, `amount`, `size`, `speed`, `color` and `seed`; the inspector lists which controls an effect uses.

`glow` blooms bright pixels when `color` is omitted. Set `color` to make a halo from the layer's alpha instead, including around dark and saturated shapes or type.

Run `veecut skills apply NAME -p PROJECT --dry-run` to see firing times without saving an edit. Full application writes regular timeline items and records the style inputs in one undo step.

`veecut status --json` and MCP `status` show `base_style` and the last applied source for each part in `style_parts`. Each entry has a registry `id`, a folder `digest` when available and a `state`: `current`, `changed`, `missing` or `unchecked`. Check before reapplying. Never fetch a missing pack or replace a changed one without approval. Manual changes can follow a style application. An older edit with no entries has no recorded part history. Saving this history requires project format 4. For older readers, use `veecut copy --for-v3` (MCP `copy_project` with `for_v3: true`).

To use one part, add `--only canvas|look|captions|text|clips|transitions|overlays|music|sfx` (MCP `only`), choosing a single section declared by the pack. An undeclared section errors with the available names. Studio's **Use only…** menu lists those sections. Each isolated application is one undo step, leaves `Project.style` untouched and includes only the selected section's required fonts and media. Music, sfx and overlays replace the previous generated content of that section; overlays includes both fixed overlays and trigger-generated layers.

## Example: a highlight and a story meter

```toml
schema = 1
kinds = ["explainer"]
background = "#E9E7E1"

[captions]
font = "Inter"
highlight = "#D97757"

[text.marker]
color = "#1C1B1E"
accent = "#D97757"

[clips]
motion = "push"
[clips.grade]
look = "soft_mono"

[[overlays]]
preset = "marker"
text = "The key idea"
start = 1.0
end = 3.0
position = { x = 0.5, y = 0.3 }

[[overlays]]
preset = "meter"
text = "STORY"
anim_in = "none"
anim_out = "none"

[sound]
cut = "kit:sub_boom"
```

For portrait pixel styling, start from `veecut-arcade/veecut.toml` instead. Its `Press Start 2P` family is bundled from upstream Google Fonts under the OFL. VeeCut's built-in look instructions and values are MIT; that licence does not cover outside packs or grant rights to their assets.
