---
name: archive-cutout
description: Cut short talking-head and podcast highlights with archive stills, paper cards and words timed to speech.
license: MIT
---

# Archive Cutout

Use this look for a 15–60 second speech highlight with a clear point and objects or documents worth showing. Start with a cut and a word-timed caption track. Leave longer interviews, tutorials and slow stories alone. Compose the cut in 16:9 and keep the composition intact if delivering it inside a black vertical matte.

## Fill the pictures slot

1. Read the core `veecut` skill and its `reference/sourcing.md`. Preview the look with `veecut skills apply archive-cutout -p PROJECT --dry-run` to find the beats. For each card, pick one still that shows what the speaker means. Look for a clear subject, simple framing and enough detail after a monochrome crop. A light background works well for cutout-style pictures.
2. Use photos the user owns or has cleared. To find more, tell the user which providers you plan to search, then use VeeCut's licence-tracked footage search: `veecut find "brass compass" --images --from commons,openverse`. Inspect `.veecut/find/last.png` and the selected file's source page. Fetch the picture by result number with `veecut fetch N -p PROJECT` so its author, licence and source stay on the project.
3. Pass the images in card order. Use the asset IDs returned by `fetch` to keep the existing rights records attached. A repeat is fine if the same document carries two beats.

```sh
veecut skills apply archive-cutout -p PROJECT --slot pictures=asset-4,asset-5 --dry-run
veecut skills apply archive-cutout -p PROJECT --slot pictures=asset-4,asset-5
```

Each card holds one stressed word for 0.7 seconds and gets a numbered archive stamp. The speaker returns for at least one second between cards and stays on screen for the final second. If there are fewer pictures than cards, the look goes back to the first picture. With no pictures at all, the cards carry words only. VeeCut hides its usual on-screen captions for this look but keeps the caption track for SRT and VTT export. The cue lands with the card, and the pack adds no music.

Graph paper is the default. For the dark grid, add `--set paper=assets/black-grid.png` to the apply command. `accent` sets the stamp colour and `ink` sets the main word colour. Keep both readable against the light card.

## Review and credit

Preview the card entrances against the spoken onsets, check the picture fit and listen for cues that mask speech. Check the cut at its final aspect. If a source is flagged, replace it or have the user check its rights in Studio. Do not approve it yourself. Use `veecut sources --credits -p PROJECT` for the description, check the source pages for any additional obligations, and disclose crops or grading where required.

Card devices, timing and 22 synthesized WAVs from Papercut (MIT, copyright 2026 Final Phase; `sounds/LICENSE-Final-Phase.txt`). VeeCut made the grid textures. Patrick Hand and Barlow Condensed are upstream Google Fonts under SIL OFL 1.1; both notices are beside the font files. The pack includes no reference footage or scripts.
