---
name: eyeshine
description: Edit a faceless, narrated horror short with moonlit woods, drifting mist, two glowing eyes and yellow captions.
license: MIT
---

# Eyeshine

Use this 2D VeeCut adaptation of Final Phase's Blender skill for a 30 to 60 second fictional horror story in 9:16. The look edits your narration and footage. It does not build a 3D scene, track the eyes, or need Blender. The pack ships no footage or scripts.

## Write for voice and silence

Write 15 to 25 short spoken lines, one beat per line. Aim for 30 to 45 seconds on the first cut. Open on the threat in the first two or three seconds. Follow with an ordinary setup and one odd detail. Let the forest go quiet before the first glimpse of two eyes. Break one physical rule near the middle, bring the presence closer, then end on a detail that echoes the setup. Show the user the script before recording. Read it calmly and leave a deliberate beat after the silence, the broken rule and the closest sound.

An original example, with a pause after lines 6, 10 and 13:

```text
The bell rang without a clapper.
It hung from the logging gate.
I'd passed it a dozen times.
I left my truck by the ditch.
I took the path around.
The woods went quiet.
A twig cracked behind me.
Two eyes opened between the trunks.
I shut off my flashlight.
They stayed lit.
I backed out to the road.
The eyes were closer.
I could hear it breathe.
I climbed into the truck.
Something rang inside the glove box.
```

## Build the cut

1. Read VeeCut's `workflows/explainer.md` and `reference/sourcing.md`. Pick portrait-friendly night footage or stills in story order. Use a wide to establish the place, a close detail for the odd object and a dark gap between trunks for each reveal. Keep one warm light in an otherwise cold scene. Show people from behind or in silhouette. Never show a readable face or a clear creature.
2. Use original or cleared media. If you need to search, tell the user which sources you plan to use, then try `veecut find "moonlit pine forest" --images --from commons,openverse` or search `--videos` from `commons,archive`. Use `veecut fetch N -p PROJECT` and place the resulting assets without losing their source records. Check licences and flag uncertain rights for the user. Keep downloaded media in the local `footage/` folder, not in this pack.
3. Build an explainer in 9:16 with the approved narration and ordered visuals; leave recipe music unset. For local media: `veecut edit --kind explainer --aspect 9:16 --voice inbox/story.wav --broll inbox/road.jpg inbox/trunks.mp4 --motion hold --no-render`. Use more than two shots for a real story. Trim or replace pictures so the hardest cuts land just ahead of the spoken beat (about 0.2 to 0.35 seconds). The recipe can shorten pauses: restore authored silence before applying. Leave at least 1.5 seconds with no narration at the end for the black card.
4. Start with word-timed captions. Keep each caption page in sentence case and short enough to fit on one line (roughly five words or 30 characters). The look hides the normal display and makes a yellow line from each existing page. Timings and word data stay available; long existing pages must be split before applying.

```sh
veecut skills add veecut:eyeshine
veecut skills apply eyeshine -p PROJECT --slot 'title=THE BELL AT THE GATE' --dry-run
veecut skills apply eyeshine -p PROJECT --slot 'title=THE BELL AT THE GATE'
```

The title is optional. Apply after locking the cut. Reapplying replaces generated layers and cue edits, so place or adjust them after the last apply.

## Place the eyes and check the mix

- First say `eyes` over the distant reveal. Use `lit` at the broken rule near the midpoint for the heartbeat. Say `closer` or `nearer` over a later shot for the bigger eyes and breaths. Leave at least six seconds after the closer cue so the breath finishes before the black card. `Snap` or `crack` (including `snapped` or `cracked`) adds a twig sound. Check trigger times with the dry run. If the words do not suit the story, adjust the timings instead of forcing them into the voice.
- Pin the reveals on the timeline, for example `veecut note -p PROJECT --at 12.4 'Distant eyes'`. Move both ellipses and their cue to the note after applying; keep the pair in the same dark space as the shot moves. For automatic placement in a custom copy of the pack, set the `eyes` trigger to `on = "marker"`, remove its `words` filter and set `offset = 0`. Use a single dedicated reveal marker: the engine matches marker times, not the note text. Leave the closer reveal on its own keyword.
- Keep the ambient bed low enough to hear every word. Fade it down at the stillness beat in the timeline if the story needs quiet there. Check the first reveal, the blink, the closer pair and the black card frame by frame. Reframe rather than lighting a face or showing the whole creature. Avoid brightening the whole screen for a reveal; keep large flashes to three or fewer in any second.
- The last card says “Fictional story.” Start the upload caption or description with “This is a fictional story.” Add any media credits from `veecut sources --credits -p PROJECT` and check each source page for any extra requirements.

Adapted from Eyeshine, copyright 2026 Final Phase (MIT; see `LICENSE`). The sound kit is synthesized by VeeCut and the look uses VeeCut's bundled fonts.
