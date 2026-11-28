---
name: gallery
description: Edit a talking head with paper cutaways, a climbing graph, original pictures and a blue quote card.
license: MIT
---

# Gallery

Ask for SHORT (9:16, Reels or Shorts) or LONG (16:9, YouTube) if the user has not specified a format. Start with `talking_head_short` or `talking_head_long`, respectively. Gallery keeps the project canvas and uses the same centered composition at both sizes. In a long edit, plan cutaways one section at a time and start each new idea on the speaker.

## Prepare the footage

1. Build a talking-head draft with word-timed captions. For example, `veecut edit inbox/take.mp4 --kind talking_head_short --aspect 9:16 --no-render`. For LONG, use `--kind talking_head_long --aspect 16:9`. Keep caption pages at five words or fewer, and mark one important word per page when a word deserves emphasis. Cut false starts and excessive silence before applying the look.
2. Keep the camera natural. Use `veecut status -p PROJECT --json` to find the main-track speaker clips. Before applying, patch each speaker clip with `{"zooms":[],"ken_burns":null,"grade":null,"transition":null}` using `veecut ops`. This clears recipe punch-ins and any previous clip treatment. Gallery resets the global grade; a style cannot clear the speaker's clip settings. Choose a take that fits the canvas or check its crop. Remove any recipe title or title cue that competes with the opening.
3. Supply photos the user owns or has permission to use. Use a painting when the line is about art, a place, a person or a feeling; verify the specific image's rights on its source page. For a public-domain painting:

   ```sh
   veecut find 'J. M. W. Turner Norham Castle sunrise' --images --from commons
   veecut fetch N --role image -p PROJECT
   veecut sources --credits -p PROJECT
   ```

   Replace `N` with the verified result. Prefer public domain, Public Domain Mark or CC0 for the work and the reproduction. Keep the source record, author, licence and any required credits. An old painting does not make every photograph of it public domain. Leave uncertain assets out. Do not pull material from the Canvas archive.

## Apply and check the cut

```sh
veecut skills add veecut:gallery
veecut skills apply gallery -p PROJECT --dry-run
veecut skills apply gallery -p PROJECT
```

When working in a VeeCut checkout, use `veecut skills add ./looks/gallery` instead of the catalog install. Gallery uses the project's stills in asset order and cycles through them. To set a different order, add `--slot pictures=asset-3,asset-4` to both apply commands. With no stills, the picture beat stays on paper with type. Confirm every picture belongs to the spoken beat it illustrates.

Gallery picks speech onsets about four seconds apart, one per caption page. It leaves the first and every fifth cue to the speaker; the others rotate through blue line, graph, picture and quote. Each cutaway holds 3.2 seconds and has one quiet VeeCut kit sound. The cut back to the speaker is silent. With close-set cues the cut moves about every 2.4 seconds, with the speaker visible about a third of the time. Check the actual timeline for 30 to 35 percent face time and holds no longer than 4.5 seconds. Sparse speech and short clips leave more time on the face. Adjust the beats to fit the script; keep the speaker on screen for a new idea and cut away when the line describes something the viewer can see.

Use the dry-run firing times as a starting point. For story-specific cues, make a local copy of the style under a new name, then replace a rotating trigger's `words = "all"` with its exact spoken cue words, and remove its `every` and `phase`. Do the same for the other scene triggers and keep the cutaways at least 3.2 seconds apart to avoid overlaps. Pick a quote cue at the start of the actual punchline. If it spans more than one caption page, patch the blue card's text to the full spoken line after applying.

On the graph, use an actual spoken rise or sequence. The dark card has three held steps. To sync them exactly, read the onsets in the caption track, subtract the start of the ball item, and patch its `motion.keys` times with `veecut ops`. Keep the first key at `0` and `ease: "step"` on the three moves. Use the graph as an illustration of the speech, not as a chart of invented data. Reapplying a style replaces its generated items, so finish these adjustments after the last apply.

Review a frame from each beat and each picture landing. The small words replace one another on their onsets; a large Inter word holds the emphasis, and the quote uses Playfair Display Italic. Fade, scale and lift stand in for optical blur. The split stroke, stair-step plot and paper texture are drawn from native shapes. There are no SVG icons, painted silhouettes, simulated camera tracking or directional smears. Gallery adds no music.

Original MIT work after the free Canvas skill. No Canvas files ship with Gallery.
