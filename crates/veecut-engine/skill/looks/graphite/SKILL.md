---
name: veecut-graphite
description: Apply a 9:16 talking-head look with white phrase captions, red handwritten accents and grey graph-paper cutaways timed to speech.
license: MIT
disable-model-invocation: true
---

# Graphite look

Use the core `veecut` skill for the edit. Start with `veecut edit inbox/TAKE.mp4 --kind talking-head-short --skill veecut-graphite --json`, or apply to an existing project with `veecut skills apply veecut-graphite -p SLUG`. The look also suits short podcast edits and clips where the speaker fills a vertical frame.

Keep the camera framing and colour natural. Start with a clean edit and no separate hook or B-roll if you want the Graphite cutaways to carry the graphics. The look leaves existing camera moves, music and other overlays alone.

Keep a Caption track with timed words. This look hides VeeCut's usual captions and uses their timing to place white phrases at chest height. Review the words marked for emphasis and keep the one that matters in each phrase. That mark triggers the red script and shimmer. Longer marked words can start a grey graph-paper card with a soft pop and two clicks. The speaker's audio continues, and card words replace one another as they are spoken. Without timed words the graphics cannot fire; without emphasis marks only the white phrases appear.

Use `veecut skills apply veecut-graphite -p SLUG --dry-run` to see the trigger times. Check the framing and text on the first marked word, on both sides of a card cut and during the closing phrase with `veecut frame -p SLUG --at T`. In Studio, don't export unless asked.

This native look uses a straight stroke and an unbranded foil tile in place of the original 3D props. It does not include the original renderer, scripts, example footage or music. Adapted from Graphite (MIT, Copyright (c) 2026 Final Phase); see `LICENSE`.
