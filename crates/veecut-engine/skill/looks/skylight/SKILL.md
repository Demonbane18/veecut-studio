---
name: veecut-skylight
description: Apply VeeCut's premium podcast-clip look with lowercase DM Sans captions, one pale keyword, focus-in cuts and slow B-roll drift on a 9:16 canvas. Suits podcast clips and short interview moments.
license: MIT
disable-model-invocation: true
---

# Skylight look

Use the core `veecut` skill for the editing workflow. Start with `veecut edit inbox/PODCAST.mp4 --kind clips --clips 2 --skill veecut-skylight --json` to find the best moments in a long recording. For one conversation already cut to length, use `--kind podcast --aspect 9:16 --skill veecut-skylight`. Apply the look to an existing project with `veecut skills apply veecut-skylight`.

Skylight clips open on the interviewer's question, then stay with the guest. After the draft, run `veecut frames -p SLUG` and check the opening shot. If the draft does not start on the question, say so and offer to cut it in (`veecut transcript-search "the question words"`, then a cut). Add a `lower_third` name card on each speaker's first line when the user gives names and titles. Keep clips between 40 and 60 seconds when the source allows it.

The pack sets 9:16, lowercase white DM Sans captions about 65% down with no box or stroke and a pale `#CFE0F5` keyword, a blue `#2A5CFF` band for the `marker` preset, a 0.17-second blur-to-sharp focus transition on every cut and a slow push on B-roll. Grades never touch the speaker's own camera. It adds no music or sound effects; use the user's own licensed bed if requested.

Run `veecut skills check veecut-skylight`, then inspect caption pages near a face and the first frame of each cut with `veecut frame --at T`. In Studio, do not export unless asked. For a custom version, save the project's look with `veecut skills new my-skylight --from-project`, then edit its `veecut.toml`, check and reapply.

## What VeeCut cannot reproduce

Say these plainly if the user asks for them:

- Two caption weights: a thin lead-in over one bold keyword. VeeCut draws one caption line style, so the keyword is marked by colour.
- Generated worlds (objects floating in a sky, studios, space) and the white "light paper" animations. Bring finished, rights-cleared clips in as B-roll instead.
- Hand-drawn arrows and selector boxes.
- Face-tracked multi-camera reframing. VeeCut's own face crop and punch-ins are used.

## Disclosure

VeeCut's own MIT instructions and look values. The style follows Skylight, a free MIT skill by Final Phase (Copyright (c) 2026 Final Phase) for premium 9:16 podcast clips. Skylight's style was learned from Joseph (Video Editing)'s YouTube tutorial on premium podcast clips; this look is rebuilt from scratch from Skylight's published style numbers. Skylight's Node, Python and HyperFrames pipeline cannot run in VeeCut, and no Skylight code, artwork, sounds or fonts are included. DM Sans comes from upstream Google Fonts under the OFL and is bundled with VeeCut.
