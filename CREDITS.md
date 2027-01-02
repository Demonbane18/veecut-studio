# Credits

VeeCut Studio learned from other people's work. This file says from whom and what, and under which license. VeeCut is written in Rust and reimplements the ideas below in its own code.

## Projects VeeCut learned from

[free247editor](https://github.com/riecodes/free247editor) by riecodes, MIT. The workflow ideas: an `inbox/` for raw recordings and an `outbox/` for numbered drafts and finals, notes that become lasting rules in `my-rules.md` (rules beat style, style beats house style), the short multiple-choice style setup with a 5-second sample, plain-word notes in English, Tagalog and Taglish, and the choice between free local transcription and a free Groq key.

[Herk Edit Kit](https://github.com/nateherkai/herk-edit-kit) by Nate Herk, MIT. The editing playbook behind the recipes, with its rules and numbers: cutting pauses and keeping natural breaths, finding stutters, false starts and retakes, caption size, timing, color, contrast ("never white on light") and placement, the camera rhythm of punch-ins and shot lengths, story beats, music and sound effect levels, and the checks before delivery. The AI Automation Society brand assets in that kit belong to their owner and are not used here.

[OpenCut](https://github.com/OpenCut-app/OpenCut), MIT. Feature ideas for the desktop editor: the panel layout, a magnetic main track, timeline behaviors and the default keyboard shortcuts, one Editor API for every change, and the ideas for an MCP server and headless use. VeeCut uses no OpenCut code, name or logo.

[awesome-claude-video-skills](https://github.com/zhuyansen/awesome-claude-video-skills) by zhuyansen. The list itself is CC0 1.0, and it is the source of VeeCut's skills catalog. Each listed skill keeps its own license. VeeCut installs a skill from its own repository at a pinned commit and records that commit in `skills.lock.json`.

NextPhase Editor V1 by Jad M.H and the NextPhase AI community, a free Claude Code and OpenCode skill that turns a talking head into a fast documentary edit. VeeCut's documentary edit uses its ideas and published measurements: the pace of picture changes and the face share, the per-picture grades and their shares, the cut effects and their frame counts, the display tiers and their sizes, word-by-word captions that turn to ink on light pictures, the sound grammar (a click on every change, its lag after the picture, its level under the voice and the roles of the kit), a music bed about 5.5 LU under the voice that is cut under the punchline instead of ducked, the footage sources and their traps, and re-transcribing the render to catch masked words. Its licence allows making videos with it but not repackaging it, so none of its code, text, design tokens or sound files are included. VeeCut's code and sounds are its own.

Arcade Motion Graphics and Motion Graphics V3 by Jad M.H (NextPhase AI), two free skills reviewed on 2026-11-05. The `veecut-arcade` and `veecut-editorial` looks, the Marker and Meter text presets, the pixelate grade and transition, and the chiptune, coin and blip sounds follow their published timings, sizes and colours. Neither pack carries a licence, so this repository contains none of their code, text, art, fonts, sounds or examples. The implementations and the built-in look files are new MIT work. Reviewed archives: `arcade.zip`, SHA-256 `8f958d78eb1c93d124720ecbdcf848145ff0029dbac0a87412cb08fc1f6c047b`, and the Motion Graphics V3 ZIP, SHA-256 `1b75437bbf599471a69a6187e533be4aa3cf4a170083f8a293711d5eef878e34`.

Archive Cutout adapts card devices and timing from Papercut (MIT, copyright 2026 Final Phase) and redistributes its 22 synthesized WAVs with the original notice in [`looks/archive-cutout/sounds/LICENSE-Final-Phase.txt`](looks/archive-cutout/sounds/LICENSE-Final-Phase.txt). VeeCut made the grid textures and ships no scripts or reference media from the pack. [Patrick Hand Regular](https://github.com/google/fonts/tree/5026800714d07231937d92eb4cceabf06e05d74e/ofl/patrickhand) and [Barlow Condensed SemiBold](https://github.com/google/fonts/tree/5026800714d07231937d92eb4cceabf06e05d74e/ofl/barlowcondensed) are unmodified upstream Google Fonts under SIL OFL 1.1, with their own notices in `looks/archive-cutout/fonts/`.

Graphite (MIT, copyright 2026 Final Phase) is the source for the typography, timing and graph-paper cutaways in `veecut-graphite`. The native look ships with [the original MIT notice](crates/veecut-engine/skill/looks/graphite/LICENSE) and uses VeeCut shapes and synthesized cues. It includes no Graphite scripts, reference media or brand art.

Eyeshine (MIT, copyright 2026 Final Phase) is a Blender horror skill; the `eyeshine` add-on adapts its story rules, moonlit look, glowing eyes, captions and sound design for 2D narration over stills or footage, with the original notice in [`looks/eyeshine/LICENSE`](looks/eyeshine/LICENSE). No upstream scripts, models, fonts or footage are included. Reviewed archives: `graphite-skill.zip`, SHA-256 `49c908329a50d5fcb91a135d35bcc5c81f2a0592523185178f40c32d24e9f76b`, and `eyeshine-skill.zip`, SHA-256 `8d219cfffefcb88809a710f62da5c73239551918f67f7b03c9cc2810a261c392`.

VeeCut synthesizes seven kit sounds in Rust (`tonal_pop`, `shimmer`, `forest_night`, `heart_thud`, `breath_in`, `breath_out`, `twig_snap`) from Graphite's and Eyeshine's code recipes by Final Phase (MIT, copyright 2026 Final Phase). The [original MIT notice](crates/veecut-engine/src/sfx/LICENSE-Final-Phase.txt) is included; no recordings or pack scripts ship.

[Final Phase Lite](https://github.com/Jadouminou/final-phase-lite) by Jadouminou (MIT), reviewed at `bf3114a` on 2026-11-27. Studio's agent panel follows its ideas: a live step feed with a clock and the agent's plan, a warning when the agent goes quiet, circling something on a paused frame to say what to change, a note history that brings back each note's moment and circle, and a cost line per run. VeeCut builds these natively in Rust on its own compositor and Editor API; no Final Phase Lite code or assets are included.

## Creator add-on skills

Two free skills shared on Google Drive, reviewed and tested on 2026-11-24. Users add them with `veecut skills add`; this repository bundles neither.

[Skylight](https://drive.google.com/drive/folders/1eoeFQKOTJ8IDDCpgtKWhz9ExG622jLaZ) by Final Phase, MIT (Copyright (c) 2026 Final Phase). It turns a long podcast into a premium 9:16 clip; its author says the style was learned from Joseph (Video Editing)'s YouTube tutorial on premium podcast clips and rebuilt from scratch. The built-in `veecut-skylight` look follows its published style numbers (`reference/style.md`): caption placement, case and colours, the accent palette, the focus-in cut and the B-roll drift. The look file and instructions are new MIT work; no Skylight code, art, sounds or fonts are included (DM Sans comes from its upstream release, below). Reviewed archive: `skylight-skill.zip`, SHA-256 `2c543b098dda4075e029fd3299718a36dffdccb906609236d788789c7e46c029`.

[Drama Autopilot](https://drive.google.com/drive/folders/1FOPljXnhjRbP9KLHIsB_Jg9dR2u1TPMV) ("AI Short Drama Autopilot — Free Skill"), author not named in the pack. It writes and generates a whole AI short-drama series with the Higgsfield connector. The pack has no licence file, so this repository contains none of it; VeeCut only lists it as an add-on users can import for personal use. Not run in testing because it needs paid Higgsfield credits. Reviewed archive: `drama-autopilot.zip`, SHA-256 `923a11c78f15c67e2cac73b778c9c35fbaf34ab9a4c6ce250a1e81bc643c2b16`.

## Faceless and animated shorts source review

Reviewed on 2026-11-02. VeeCut adopted narration-first visual ordering, original script/beat planning and restrained hold/push/glide guidance. Camera easing is independently implemented in the shared Rust compositor. No source text, code, reference media, voices or brand styles from these packs are bundled.

- [claude-animated-shorts](https://github.com/mromidev/claude-animated-shorts/tree/e3b817b6afc6cd413466d43f11ba31209e034bbf), by Mr omi, commit `e3b817b6afc6cd413466d43f11ba31209e034bbf` (2026-11-01). Software and docs are MIT; reference frames and contact sheets are for private style study only, not redistribution, publication or model uploads. Its templates lack the surrounding Remotion app, package manifests/lockfiles, narration/timings and referenced Kenney GLBs. Remotion has a [separate licence](https://www.remotion.dev/docs/license/faq) with limited free eligibility; the pack's MIT licence does not cover every dependency, input or generated output.
- [Faceless Videos Skill v2](https://drive.google.com/drive/folders/1xQ3pafb6-C-L970X7UKEWulQkQe_ZTsi), reviewed [ZIP](https://drive.google.com/file/d/17_qG49TkOfKQK4_yhYOfaNG2dyb-sdKl/view), SHA-256 `cb411ea9152e429d2a838df7f2ab9780a08374bc8333b9911e17f1836e7c82e8`. No publication date or Git revision supplied. `faceless-videos/LICENSES.md` grants informal use/remix/share permission for original work, without a named whole-pack SPDX licence; do not describe the pack as MIT. Example AI style sheets/stills/maps allow learning and own-video use, and supplied music allows own-video use. Those permissions do not establish unrestricted asset redistribution or a complete rights chain. Dependencies retain their separate licences.

The Drive pack contains Lamplit Ink (inked survival scenes), Red Ghost (3D horror rooms), Sunlit Explainer (3D history/object scenes), Stickman (2D illustrated rooms) and Clay Atlas (generated stills with depth-camera motion). VeeCut does not reproduce these five renderers or supply character/depth generation. Their finished, rights-cleared clips can be imported as ordinary media.

### Execution and cost limits

This was a static source review, not a safety certification or a reproduced render benchmark. Neither pack is installed globally or needed for the native workflow. The animated pack assumes Claude access and a separate rendering project. The Drive pack renders locally but setup downloads dependencies/models; Claude and image-tool usage can cost money. Optional ACE-Step music generation has a roughly 15 GB installation and a stated 16 GB Apple Silicon memory requirement; VeeCut does not install it.

Do not run unknown root skills or installers on the strength of this review. The Drive setup executes a remote installer and uses unpinned dependencies; some model downloads lack digest checks. Its self-test deletes its working folder, and its browser capture workers can survive failures. Animated templates also have missing assets and environment-specific helpers. Keep external generation separate, review its dependencies and licences first, and use original narration and owner-created or licensed visuals.

## Rules adapted from catalog skills

Some workflow files in the built-in skill (`crates/veecut-engine/skill/workflows/`) restate rules from these catalog skills in our own words, with a link to the source. Each was read at the commit below.

| Skill | License | Commit | Used in |
| --- | --- | --- | --- |
| [kmilo93sd/agent-video-editor](https://github.com/kmilo93sd/agent-video-editor) | MIT | `8e32c0a` | tutorial, podcast, vlog |
| [gquthier/autonomous-sop-video](https://github.com/gquthier/autonomous-sop-video) | MIT | `19a7f7f` | tutorial |
| [vincentsch/explainroo](https://github.com/vincentsch/explainroo) | MIT | `e95232c` | explainer |
| [znyupup/ai-video-editing-skill](https://github.com/znyupup/ai-video-editing-skill) | MIT | `b6429ab` | vlog |
| [charlie947/motion-graphics-skills](https://github.com/charlie947/motion-graphics-skills) | MIT | `229022e` | promo |
| [Finderchangchang/promo-video-skill](https://github.com/Finderchangchang/promo-video-skill) (BrewReel) | Apache-2.0 | `217eb1f` | promo |
| [BuzyOwl/song-video-director](https://github.com/BuzyOwl/song-video-director) | MIT | `c0f4752` | music-video |
| [EGSECDA/vocaloid-style-mv-pipeline](https://github.com/EGSECDA/vocaloid-style-mv-pipeline) | MIT | `13b380d` | music-video |

## Bundled fonts

The caption and text fonts in `crates/veecut-engine/assets/fonts/` are under the SIL Open Font License 1.1. Each family's `OFL.txt` sits next to its font files.

| Family | Files | Copyright |
| --- | --- | --- |
| Abril Fatface | Regular | TypeTogether; Reserved Font Names "Abril" and "Abril Fatface" |
| Anton | Regular | The Anton Project Authors |
| Archivo Black | Regular | The Archivo Black Project Authors |
| Bebas Neue | Regular | Dharma Type |
| Inter | SemiBold | The Inter Project Authors |
| Montserrat | Bold, ExtraBold, Black | The Montserrat.Git Project Authors |
| Playfair Display | Bold Italic | The Playfair Display Project Authors; Reserved Font Name "Playfair Display" |
| Bodoni Moda | Bold | The Bodoni Moda Project Authors |
| Poppins | Bold | The Poppins Project Authors |
| Press Start 2P | Regular | The Press Start 2P Project Authors; Reserved Font Name "Press Start 2P" |
| DM Sans | Light, Bold | The DM Sans Project Authors |
| Plus Jakarta Sans | Upright variable | The Plus Jakarta Sans Project Authors |
| Kaushan Script | Regular | Pablo Impallari and Igino Marini; Reserved Font Name "Kaushan Script" |

The documentary fonts come from their upstream projects, not from any kit. Playfair Display Bold Italic is Google's static release at google/fonts commit `d08233f9c581786e8c834a1f0695a4f27869c119`. Bodoni Moda Bold is a static instance (weight 700, optical size 96, made with fontTools 4.68) of `ofl/bodonimoda` at google/fonts commit `634558fcbd9225a88591dec164f9fdb2716d0bf5`. Montserrat Black is the designer's static TTF from JulietaUla/Montserrat at commit `679ead9bcd0d6cef6d3712369dc49fe72e8bd8d7`.

Press Start 2P, by CodeMan38, is the upstream file from [google/fonts `ofl/pressstart2p`](https://github.com/google/fonts/tree/main/ofl/pressstart2p), TTF SHA-256 `034c77f1f05ec89421e4a63f0e3a4ca1ecf852cc6d2bf611f126f275728e017d`, with its licence in `assets/fonts/PressStart2P/OFL.txt`. It was not taken from any skill pack.

DM Sans Light and Bold are static instances (optical size 14, weights 300 and 700, made with fontTools 4.68) of Google's variable `DMSans[opsz,wght].ttf` at [google/fonts commit `06bfe0d62a98375cb09c942fa18e68bd32cff057`](https://github.com/google/fonts/tree/06bfe0d62a98375cb09c942fa18e68bd32cff057/ofl/dmsans), with its licence in `assets/fonts/DMSans/OFL.txt`. They were not taken from the Skylight pack.

Graphite uses the unmodified [Plus Jakarta Sans variable face](https://github.com/google/fonts/tree/25a276f3bd3151971e8af3d56f43c9f9a168ee07/ofl/plusjakartasans) at weights 700 and 800 and [Kaushan Script Regular](https://github.com/google/fonts/tree/9b91478f6de1e970b829614c356f6491b97f118d/ofl/kaushanscript), both from Google Fonts under SIL OFL 1.1.

## The editor's typeface and icons

VeeCut Studio's interface is set in [Inter](https://github.com/rsms/inter) 4.1 by Rasmus Andersson, SIL OFL 1.1: the unmodified Regular, Medium and SemiBold files of the [release](https://github.com/rsms/inter/releases/tag/v4.1), with its licence in `crates/veecut-studio/assets/fonts/Inter/OFL.txt`. Release ZIP SHA-256: `9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e`.

Its icons are [Phosphor](https://github.com/phosphor-icons/web) 2.1.2, MIT, copyright 2020-2021 Phosphor Icons: the regular and fill fonts of the npm package `@phosphor-icons/web`, cut down to the icons Studio draws by `scripts/icons.py`, with the licence in `crates/veecut-studio/assets/fonts/Phosphor/LICENSE.txt`. Package SHA-256: `40e3096099ca818c047979cece6a3764944d5200c67b64092f7bcd8bcd1d2b08`.

Deleted projects go to the system's Trash through the [trash](https://github.com/Byron/trash-rs) crate, MIT, copyright 2019 Artúr Barnabás Kovács.

## Stickers

The 157 sticker pictures in `crates/veecut-engine/assets/stickers/` are the 3D style of Microsoft's [Fluent Emoji](https://github.com/microsoft/fluentui-emoji/tree/1ffb34c752ecf5d402f04cfb4b392c77f57c54bc), MIT, copyright Microsoft Corporation, at commit `1ffb34c752ecf5d402f04cfb4b392c77f57c54bc`. `scripts/stickers.py` fetches them from there and stores each as a 256 pixel WebP under its own file name; nothing else is changed. The licence is in `crates/veecut-engine/assets/stickers/LICENSE.txt`. A video made with them needs no credit. The arrows, marks and labels among the stickers are VeeCut's own, drawn from its shapes and text.

## Face detection model

`crates/veecut-engine/assets/models/face_detection_yunet_2023mar.onnx` is YuNet by Shiqi Yu, Wei Wu, Hanyang Peng and others, MIT, copyright 2020 Shiqi Yu: the unmodified file of the [OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/f12e12798e8314f7c074a6656816c048dcc95b7a/models/face_detection_yunet) at commit `f12e12798e8314f7c074a6656816c048dcc95b7a`, 232,589 bytes, SHA-256 `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`. The license text is in `assets/models/LICENSE-yunet.txt`. VeeCut runs it in Rust; how the boxes are read from its output follows OpenCV's `FaceDetectorYN` (Apache-2.0).

## First names

`crates/veecut-engine/assets/names/first-names.txt` tells names on a screen recording from other words. It is the `propernames` list that comes with FreeBSD and macOS (`/usr/share/dict`), without names that are mostly other words, and with about 170 that are common in the Philippines.

## Cut-out model

`veecut cutout` and blurring or removing a background use MODNet by Zhanghan Ke et al. ([github.com/ZHKKKe/MODNet](https://github.com/ZHKKKe/MODNet)), Apache-2.0, through the ONNX export [Xenova/modnet](https://huggingface.co/Xenova/modnet) (Apache-2.0 on its model card). VeeCut pins revision `fa2fa546052fba4c08921230a26cc69a333fca12`, file `onnx/model.onnx`, 25,888,640 bytes, SHA-256 `07c308cf0fc7e6e8b2065a12ed7fc07e1de8febb7dc7839d7b7f15dd66584df9`. The model is not bundled: it is downloaded on first use to `~/.veecut/models/` and checked against that size and hash.

## Smooth skin

The smoothing in `crates/veecut-engine/src/render/skin.rs` is a guided filter after Kaiming He, Jian Sun and Xiaoou Tang, "Guided Image Filtering" (ECCV 2010). The code is VeeCut's own, written from the paper.

## Voices

`veecut say` and scripts in `veecut edit` speak with these on the user's own computer. No model is bundled. What comes with VeeCut is one short sentence said by each of them (`crates/veecut-engine/assets/voices/`, 20 files of about 15 KB, made on 2026-12-24 with `scripts/voice-samples.sh`), to choose a voice by ear. After the user agrees to the size, VeeCut downloads them from the pinned releases into `~/.veecut/models/` and `~/.veecut/programs/` and checks each file against its size and SHA-256 (`crates/veecut-engine/src/speak/voices.rs`). A video made with them needs no credit.

| What | By | License | Used for |
| --- | --- | --- | --- |
| [Phonon 31M English](https://huggingface.co/gradium/phonon-31m-en) and ten of its [voices](https://huggingface.co/gradium/phonon-voices) | Gradium | Apache-2.0 | English |
| [ZONOS3-Mini](https://huggingface.co/Zyphra/ZONOS3-Mini) with its built-in voices, in the [GGUF copy by ggml-org](https://huggingface.co/ggml-org/ZONOS3-Mini-GGUF) | Zyphra | Apache-2.0 | Filipino, English and seven more languages |
| [llama.cpp](https://github.com/ggml-org/llama.cpp) release b13368 | The ggml authors | MIT | runs ZONOS3-Mini, as a separate program |
| The [recording behind the voice Tala](https://huggingface.co/CholoAsis/qnvoice-filipino-voxcpm2-gguf), a synthetic speaker | O. P. Asis | free to use, also commercially, when the app cites the work below | Filipino |

Asis, O. P. (2026). *Offline Filipino Speech on iOS with Quantized VoxCPM2* [Preprint]. Zenodo. https://doi.org/10.5281/zenodo.24022272

The Gemini and ElevenLabs voices run at Google and ElevenLabs with the user's own key and under their terms. ElevenLabs' free plan asks for a credit and allows no commercial use. Higgsfield's voices, songs and sounds are made by its service for the user's own credits under [its terms](https://higgsfield.ai/terms-of-use-agreement). The voices and songs come from ElevenLabs, with [music terms](https://elevenlabs.io/music-terms) of its own, and the sounds from the model `mirelo_text_to_sfx_2`. Nothing of them is bundled.

## Voice clean-up

A clip's clean-up uses [nnnoiseless](https://github.com/jneem/nnnoiseless) by Joe Neeman, a Rust port of [RNNoise](https://github.com/xiph/rnnoise) by Jean-Marc Valin, Mozilla and the Xiph.Org Foundation, with its trained network inside. Both are under the BSD 3-Clause license.

## Sound effects

The sound kit in `.veecut/sfx/` and the music of `veecut music` are synthesized by VeeCut's own code. They contain no recorded or third-party samples, and the music follows no existing song.

## Logo

The logo is VeeCut's own drawing. Its letters started as [Plus Jakarta Sans](https://github.com/tokotype/PlusJakartaSans) (SIL OFL 1.1), redrawn to match the mark.

## Sample recording

The voice of the sample recording (`crates/veecut-engine/assets/sample/voice.m4a`) was generated on 2026-12-11, and its last line on 2026-12-24, with [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) (Apache-2.0), voice `af_heart`. The script is VeeCut's own. Its word timings (`transcript.json` beside it) come from whisper.cpp's large-v3-turbo model, with misheard words and the times of the last line corrected by hand. VeeCut draws the picture on your computer when it installs the sample.

## Main libraries

Licenses as reported by `cargo metadata --format-version 1`.

| Library | Version | License | Used for |
| --- | --- | --- | --- |
| egui and eframe | 0.37.0 | MIT OR Apache-2.0 | the desktop editor |
| cosmic-text | 0.19.0 | MIT OR Apache-2.0 | text shaping and layout |
| tiny-skia | 0.12.0 | BSD-3-Clause | drawing frames, text and captions |
| whisper-rs and whisper-rs-sys | 0.16.0, 0.15.0 | Unlicense | local transcription |
| whisper.cpp (bundled in whisper-rs-sys) | | MIT, The ggml authors | the speech recognition engine |
| nnnoiseless | 0.5.2 | BSD-3-Clause | cleaning up voices |
| fast_image_resize | 6.1.0 | MIT OR Apache-2.0 | scaling video frames |
| cpal | 0.18.2 | Apache-2.0 | recording voice-overs (and, inside rodio, playback) |
| ureq | 3.5.0 | MIT OR Apache-2.0 | downloads: models, the catalog, skills, Groq, found footage |
| tract-onnx | 0.23.9 | MIT OR Apache-2.0 | running the cut-out and the face model in Rust |
| ptts, with xn | 0.10.1, 0.2.16 | MIT OR Apache-2.0 | running the English voices in Rust |
| zyphra-textnorm | 0.4.3 | MIT AND Apache-2.0 AND Unicode-3.0 | numbers, dates and prices as words for a voice |
| base64 | 0.23.1 | MIT OR Apache-2.0 | sound to and from the voice programs and services |
| zip | 2.6.1 | MIT | reading `.zip` skill archives |
| arboard | 3.7.0 | MIT OR Apache-2.0 | copying a finished video as a file (egui already uses it for text) |
| objc2 | 0.6.5 | MIT | Quit in the menu of a Mac |
| objc2-app-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT | the same, and the reduce-motion setting of a Mac |

`cargo metadata` lists every other dependency with its license. The macOS and Windows ZIPs carry every license text in `THIRD_PARTY_NOTICES`, written by `scripts/third-party-notices.py`.

## Not bundled

ffmpeg and ffprobe are separate programs that VeeCut runs and does not ship. You install them yourself, or VeeCut downloads them when you ask it to: for a Mac the builds of [Martin Riedl](https://ffmpeg.martin-riedl.de), for Windows the essentials build of [Gyan Doshi](https://www.gyan.dev/ffmpeg/builds/), both of FFmpeg 9.1 under the GPL, version 3. Their sources are at [ffmpeg.org](https://ffmpeg.org/download.html). Whisper models are downloaded on first use from the whisper.cpp model repository on Hugging Face into `~/.veecut/models`.

## Found footage

VeeCut bundles no footage. `veecut fetch`, `veecut edit --find`, and the searches under **Media > Stock** and **Audio** in the app download files from these providers on request, under each provider's terms:

- NASA Image and Video Library: NASA's media usage guidelines (https://www.nasa.gov/nasa-brand-center/images-and-media/). NASA's own media is public domain; files credited to others are flagged.
- Wikimedia Commons: each file has its own licence.
- Internet Archive: each item has its own licence; the Prelinger collection is public domain.
- Openverse: each picture, track and sound carries its own Creative Commons licence or public domain mark. The music is mostly from Jamendo, the sounds from Freesound.
- Pexels: the Pexels License (https://www.pexels.com/license/).

Each downloaded file keeps its own licence. VeeCut records it with the source page, author and credit line in the project's `sources` and in a `.source.json` file beside the download.

Gallery is original MIT work after the free Canvas skill. Canvas is free to use for making videos, but it provides no open-source licence for redistribution. Gallery uses only published measurements and techniques for its pacing, typography and scene design. No Canvas code, text, CSS, fonts, icons, images, sounds or example renders are included. Reviewed archive SHA-256: `d644fae944ec978567cc7103a493743b0a4011076ec38e51a2bc4a5119064253`.

Gallery's Inter Black is the unmodified TrueType face from the [official Inter 4.1 release](https://github.com/rsms/inter/releases/tag/v4.1), under SIL OFL 1.1. Its notice is in [`looks/gallery/fonts/Inter/OFL.txt`](looks/gallery/fonts/Inter/OFL.txt). Font SHA-256: `6342d3ea6dc088b43867f615e807d898adf100c93edb978b8e52c5eb71a264da`.
