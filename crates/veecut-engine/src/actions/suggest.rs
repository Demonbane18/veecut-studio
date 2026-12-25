//! The next steps a creator would want for this edit, from what is there and what is missing.

use super::said::Said;
use super::{
    Inputs, Scene, Suggestion, captions, chosen, cuts, frame, loudness, picture, pictures, quote,
    seconds, sound, text,
};
use crate::project::{
    AssetRole, CaptionMode, CaptionStyle, Clip, Item, ItemBody, LookPreset, LoopAnim, Project,
    TextPreset, Track, TrackKind, Transition, TransitionKind, VideoKind,
};
use crate::recipes::{count, speakers};
use crate::{look, ops, stickers};

/// Decibels between the words of a recording and its quiet moments, below which there is noise.
const NOISE_DB: f32 = 24.0;

struct Ranked {
    /// Higher comes first.
    rank: i32,
    suggestion: Suggestion,
}

struct List(Vec<Ranked>);

impl List {
    fn add(
        &mut self,
        rank: i32,
        action: &'static str,
        text: impl Into<String>,
        detail: impl Into<String>,
        inputs: &[(&str, &str)],
    ) {
        self.0.push(Ranked {
            rank,
            suggestion: Suggestion {
                action,
                text: text.into(),
                detail: detail.into(),
                inputs: inputs
                    .iter()
                    .map(|(id, value)| ((*id).to_string(), (*value).to_string()))
                    .collect::<Inputs>(),
            },
        });
    }

    /// The first `limit` that suit this kind of video. `ways`: an action may come more than once,
    /// as Bigger and Smaller do; else only the best of each.
    fn best(mut self, limit: usize, kind: VideoKind, ways: bool) -> Vec<Suggestion> {
        self.0.retain(|item| {
            let kinds = super::find(item.suggestion.action).map_or(&[][..], |a| a.kinds);
            kinds.is_empty() || kinds.contains(&kind)
        });
        self.0.sort_by_key(|item| std::cmp::Reverse(item.rank));
        let mut out: Vec<Suggestion> = Vec::new();
        for Ranked { suggestion, .. } in self.0 {
            let known = |s: &Suggestion| s.action == suggestion.action && !ways;
            if out.len() < limit && !out.iter().any(known) {
                out.push(suggestion);
            }
        }
        out
    }
}

fn texts(p: &Project) -> impl Iterator<Item = (&Item, TextPreset)> {
    p.tracks
        .iter()
        // One with an effect stands on an overlay track.
        .filter(|track| matches!(track.kind, TrackKind::Text | TrackKind::Overlay) && !track.hidden)
        .flat_map(|track| &track.items)
        .filter_map(|item| match &item.body {
            ItemBody::Text(text) => Some((item, text.preset)),
            _ => None,
        })
}

/// The best next steps for this project now, best first. Reads the saved words and loudness only;
/// see [`super::measure`] for real numbers on an edit that has none yet.
pub fn suggest(scene: &Scene, limit: usize) -> Vec<Suggestion> {
    use VideoKind::{
        Clips, Documentary, Explainer, MusicVideo, Podcast, Promo, TalkingHeadLong,
        TalkingHeadShort, Tutorial, Vlog,
    };
    let p = scene.project;
    let end = super::length(p);
    if end <= 0.0 {
        return Vec::new();
    }
    let kind = p.kind;
    let mut list = List(Vec::new());
    let talks = !speakers(p).is_empty();
    let on_camera = cuts::on_camera(p) && kind != Tutorial;
    let said = scene.said();
    let captioned = captions::shown(p);
    // What the person picked is what they are working on. Nothing at all is better than something
    // about the rest of the video.
    if let Some((track, item)) = picked(scene) {
        selected(&mut list, scene, said.as_ref(), captioned, track, item);
        return list.best(limit, kind, true);
    }
    let has_music = sound::beds(p).next().is_some();
    let short = p.canvas.height > p.canvas.width;

    if let Some(said) = said.as_ref().filter(|said| !said.words.words.is_empty()) {
        pauses(&mut list, scene, said);
        let plan = said.plan(scene.dir(), p, &cuts::retake_settings(), false);
        let (sure, maybe) = cuts::mistakes(&plan);
        if !sure.is_empty() {
            let saved: f64 = sure.iter().map(|r| r.end - r.start).sum();
            list.add(
                92,
                "cut_retakes",
                format!("Cut {}", count(sure.len(), "retake")),
                format!("saves {}", seconds(saved)),
                &[],
            );
        } else if let Some(first) = maybe.first() {
            list.add(
                48,
                "cut_retakes",
                format!("Cut {}", count(maybe.len(), "possible retake")),
                quote(&first.text, 40),
                &[("which", "all")],
            );
        }
    }
    if talks && !captioned {
        let rank = if kind == MusicVideo { 60 } else { 95 };
        list.add(rank, "add_captions", "Add captions", "", &[]);
    }
    if captioned && plain(&p.captions) {
        let (rank, style, name) = match kind {
            TalkingHeadShort | Clips => (74, "big_yellow", "Big yellow captions"),
            Explainer | Documentary => (56, "bold_pop", "Bold pop captions"),
            MusicVideo => (66, "karaoke", "Karaoke captions"),
            _ => (36, "clean", "Clean captions"),
        };
        list.add(rank, "caption_style", name, "", &[("style", style)]);
        if matches!(kind, TalkingHeadShort | Clips) {
            list.add(
                44,
                "caption_size",
                "Bigger captions",
                "",
                &[("size", "bigger")],
            );
        }
    }

    // Length: what the platforms take.
    let trims = matches!(
        kind,
        TalkingHeadShort | TalkingHeadLong | Podcast | Clips | Documentary | Vlog
    );
    if trims && end > 60.0 && short {
        let target = if end > 100.0 { 60.0 } else { 30.0 };
        list.add(
            70,
            "make_shorter",
            format!("Make it {}", seconds(target)),
            format!("now {}", seconds(end)),
            &[("length", &target.to_string())],
        );
    }

    let opening = texts(p).any(|(item, _)| item.start < 5.0);
    if !opening
        && matches!(
            kind,
            TalkingHeadShort | TalkingHeadLong | Clips | Explainer | Documentary | Podcast
        )
    {
        if let Some(line) = said.as_ref().and_then(text::best_hook) {
            let rank = if matches!(kind, TalkingHeadShort | Clips) {
                84
            } else {
                58
            };
            list.add(
                rank,
                "add_hook",
                "Add a hook",
                quote(&line.replace('*', ""), 40),
                &[],
            );
        } else if kind != Explainer {
            // Nobody says a line that would do, so the words are the person's.
            let words = [("text", "Your title"), ("at", "0")];
            list.add(57, "add_title", "Add an opening title", "", &words);
        }
    }
    if !texts(p).any(|(item, _)| item.end() > end - 3.0) && end > 8.0 && kind != MusicVideo {
        let rank = match kind {
            Promo => 72,
            TalkingHeadShort | TalkingHeadLong | Clips | Explainer => 40,
            _ => 24,
        };
        list.add(
            rank,
            "end_card",
            "Add an end card",
            "“Follow for more”",
            &[],
        );
    }
    if !has_music && kind != MusicVideo {
        let rank = match kind {
            // A voice over a background sounds empty before anything else is wrong with it.
            Explainer => 99,
            Vlog | Promo => 86,
            TalkingHeadShort | Clips | Documentary => 72,
            _ => 38,
        };
        let detail = if talks { "quieter while you talk" } else { "" };
        list.add(rank, "add_music", "Add music", detail, &[]);
    }
    if talks && pictures::without_pictures(p) {
        let where_from = "asks free picture sites for your words";
        list.add(99, "find_pictures", "Find pictures", where_from, &[]);
    }
    let silent = sound::silent_moments(p).len();
    if silent > 0 {
        list.add(
            46,
            "add_sounds",
            format!("Add {}", count(silent, "sound")),
            "on text and pictures",
            &[],
        );
    }

    if on_camera {
        let zoomed = p
            .main()
            .items
            .iter()
            .filter_map(Item::clip)
            .any(|clip| !clip.zooms.is_empty() || clip.ken_burns.is_some());
        let longest = p
            .main()
            .items
            .iter()
            .map(|i| i.duration)
            .fold(0.0, f64::max);
        if !zoomed && said.is_some() && longest > 7.0 && kind != Vlog {
            list.add(66, "punch_ins", "Add zooms", "in and out as you talk", &[]);
        }
    }
    if on_camera
        && !p.faces.is_empty()
        && p.canvas.backdrop.is_none()
        && !p
            .main()
            .items
            .iter()
            .filter_map(Item::clip)
            .any(|clip| clip.mask.is_some())
    {
        let rank = if short { 50 } else { 30 };
        list.add(rank, "blur_background", "Blur the background", "", &[]);
    }
    let spare = picture::unused(p);
    if !spare.is_empty() {
        let spots = picture::moments(p, said.as_ref().filter(|_| talks)).len();
        if spots > 0 && picture::bare_stretch(p) > 8.0 {
            list.add(
                78,
                "add_broll",
                format!("Add {}", count(spare.len().min(spots), "B-roll shot")),
                "from your files",
                &[],
            );
        }
        if on_camera
            && let Some(image) = spare.iter().find(|id| {
                p.asset(id)
                    .is_some_and(|a| a.kind == crate::project::AssetKind::Image)
            })
        {
            list.add(
                52,
                "picture_here",
                format!("Put {} here", picture::file_name(p, image)),
                format!("at {}", super::clock(scene.at)),
                &[("file", image), ("at", &format!("{:.2}", scene.at))],
            );
        }
    }
    if p.look.preset == LookPreset::Natural && p.style.is_none() {
        let rank = match kind {
            Vlog => 68,
            Promo | Documentary => 54,
            TalkingHeadLong => 34,
            _ => 20,
        };
        list.add(rank, "cinematic", "Cinematic look", "", &[]);
    }
    if p.look.filter.is_none() && p.style.is_none() {
        let (rank, look, name) = match kind {
            Vlog => (50, "golden", "Golden filter"),
            MusicVideo => (58, "nineties", "Nineties filter"),
            Promo => (42, "bright", "Bright filter"),
            _ => (0, "", ""),
        };
        if rank > 0 {
            list.add(rank, "filter", name, "", &[("look", look)]);
        }
    }
    if frame::open_sides(p) {
        list.add(76, "fill_sides", "Blur the empty sides", "", &[]);
    }
    if talks && noisy(scene) {
        list.add(
            64,
            "clean_voice",
            "Clean the voice",
            "takes the noise out",
            &[],
        );
    }
    if matches!(kind, Vlog | Promo | MusicVideo) {
        shots(&mut list, scene);
    }
    if kind == Podcast {
        list.add(
            22,
            "save_sound",
            "Save the sound",
            "to post on its own",
            &[],
        );
    }
    match kind {
        TalkingHeadLong | Podcast | Tutorial if !short => {
            list.add(
                28,
                "change_shape",
                "Make it vertical",
                "for TikTok and Reels",
                &[("shape", "9:16")],
            );
        }
        _ if short => {
            list.add(
                12,
                "change_shape",
                "Make it square",
                "",
                &[("shape", "1:1")],
            );
        }
        _ => {}
    }
    list.add(5, "check_video", "Check the video", "", &[]);
    list.best(limit, kind, false)
}

fn blend(p: &Project, kind: TransitionKind) -> Transition {
    let duration = kind.usual_length(p.canvas.fps);
    Transition { kind, duration }
}

/// What the cuts between shots without talking can use.
fn shots(list: &mut List, scene: &Scene) {
    let p = scene.project;
    let items = &p.main().items;
    if items.len() < 3 {
        return;
    }
    if let Some(beats) = sound::known_beats(scene)
        && let Ok((_, cuts)) = crate::derive::snap(p, scene.dir(), &beats, (0.0, super::length(p)))
        // A few cuts beside the beat are taste.
        && cuts.moved * 3 > items.len()
    {
        let off = format!("{} beside it", count(cuts.moved, "cut"));
        list.add(74, "cut_to_beat", "Cut to the beat", off, &[]);
    }
    let mut clips = items.iter().filter_map(Item::clip);
    let plain = clips.all(|clip| clip.transition.is_none());
    let (rank, kind, id, name) = match p.kind {
        VideoKind::Vlog => (
            62,
            TransitionKind::Crossfade,
            "crossfade",
            "Blend the shots",
        ),
        _ => (
            46,
            TransitionKind::ZoomIn,
            "zoom_in",
            "Zoom between the shots",
        ),
    };
    let cuts = ops::every_cut(p, Some(&blend(p, kind))).cuts;
    if plain && cuts > 0 {
        list.add(
            rank,
            "transition",
            name,
            count(cuts, "cut"),
            &[("kind", id)],
        );
    }
}

/// Whether something hums or hisses behind the voice: even the quietest moments of a recording
/// are not much quieter than its words.
fn noisy(scene: &Scene) -> bool {
    let p = scene.project;
    speakers(p).iter().any(|asset| {
        let cleaned = |clip: &Clip| clip.asset == asset.id && clip.clean.is_some();
        let mut clips = p
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .filter_map(Item::clip);
        !clips.any(cleaned)
            && loudness::saved(scene.dir(), p, asset).is_some_and(|levels| {
                let mut db: Vec<f32> = levels.iter().map(|v| 20.0 * v.max(1e-6).log10()).collect();
                db.sort_by(f32::total_cmp);
                let at = |share: usize| db[(db.len() - 1) * share / 100];
                at(90) > -50.0 && at(90) - at(5) < NOISE_DB
            })
    })
}

/// Nobody picked a look for these captions.
fn plain(style: &CaptionStyle) -> bool {
    let usual = CaptionStyle::default();
    style.mode == usual.mode
        && style.font == usual.font
        && style.size == usual.size
        && style.color == usual.color
        && style.mode != CaptionMode::Off
}

fn pauses(list: &mut List, scene: &Scene, said: &Said) {
    let p = scene.project;
    if p.kind == VideoKind::Tutorial {
        let plan = said.plan(scene.dir(), p, &cuts::settings(p.kind, false), false);
        let waits = cuts::waiting(&plan, said, 2.0);
        if !waits.is_empty() {
            let long: f64 = waits.iter().map(|(a, b)| b - a).sum();
            list.add(
                94,
                "speed_silence",
                format!("Speed up {}", count(waits.len(), "quiet part")),
                format!("{} of waiting", seconds(long)),
                &[],
            );
        }
    }
    for (pace, rank) in [("natural", 98), ("tight", 80)] {
        let settings = crate::analyze::CutSettings {
            remove_fillers: false,
            remove_retakes: false,
            ..cuts::settings(p.kind, pace == "tight")
        };
        let plan = said.plan(scene.dir(), p, &settings, false);
        let found = cuts::silences(&plan, said, p);
        let saved: f64 = found.iter().map(|(a, b)| b - a).sum();
        // A breath or two is rhythm, not dead air.
        let worth = if pace == "tight" { 1.0 } else { 0.4 };
        if saved < worth {
            continue;
        }
        list.add(
            rank,
            "cut_pauses",
            format!(
                "Cut {}",
                count(
                    found.len(),
                    if pace == "tight" {
                        "short pause"
                    } else {
                        "pause"
                    }
                )
            ),
            format!("saves {}", seconds(saved)),
            &[("pace", pace)],
        );
        return;
    }
}

/// The first selected item, on its track.
fn picked<'a>(scene: &Scene<'a>) -> Option<(&'a Track, &'a Item)> {
    let p = scene.project;
    scene.selection.iter().find_map(|id| {
        let (track, item) = p.find(id)?;
        Some((&p.tracks[track], &p.tracks[track].items[item]))
    })
}

/// What can be done to the selected `item`.
fn selected(
    list: &mut List,
    scene: &Scene,
    said: Option<&Said>,
    captioned: bool,
    track: &Track,
    item: &Item,
) {
    let p = scene.project;
    match (&item.body, track.kind) {
        (ItemBody::Caption(_), _) if captioned => {
            list.add(
                130,
                "caption_size",
                "Bigger captions",
                "",
                &[("size", "bigger")],
            );
            if plain(&p.captions) {
                list.add(
                    129,
                    "caption_style",
                    "Big yellow captions",
                    "",
                    &[("style", "big_yellow")],
                );
            }
            list.add(120, "remove_captions", "Remove captions", "", &[]);
        }
        (ItemBody::Clip(_), TrackKind::Audio) if sound::beds(p).any(|bed| bed.id == item.id) => {
            list.add(130, "remove_music", "Remove the music", "", &[]);
            list.add(
                128,
                "volume",
                "Quieter music",
                "",
                &[("of", "music"), ("change", "quieter")],
            );
        }
        (ItemBody::Clip(clip), TrackKind::Audio) => {
            let role = p.asset(&clip.asset).map(|asset| asset.role);
            let (of, louder, quieter) = if role == Some(AssetRole::Sfx) {
                ("sounds", "Louder sounds", "Quieter sounds")
            } else {
                ("voice", "Louder voice", "Quieter voice")
            };
            for (rank, change, text) in [(130, "quieter", quieter), (129, "louder", louder)] {
                list.add(rank, "volume", text, "", &[("of", of), ("change", change)]);
            }
        }
        (ItemBody::Clip(clip), TrackKind::Main) => clip_steps(list, scene, said, item, clip),
        (ItemBody::Adjust(_), _) => {
            for (rank, change, text) in [(130, "stronger", "Stronger"), (129, "softer", "Softer")] {
                if chosen::stronger(&item.effects, change == "stronger").is_some() {
                    list.add(rank, "effect_strength", text, "", &[("change", change)]);
                }
            }
        }
        (ItemBody::Text(_) | ItemBody::Clip(_) | ItemBody::Shape(_), _) => {
            if chosen::has_size(item) {
                list.add(130, "resize", "Bigger", "", &[("size", "bigger")]);
                list.add(126, "resize", "Smaller", "", &[("size", "smaller")]);
            }
            if chosen::can_move(item) {
                let still = stickers::repeat(item) == LoopAnim::None;
                let (text, way) = if still {
                    ("Make it wiggle", "wiggle")
                } else {
                    ("Stop the movement", "still")
                };
                list.add(128, "keep_moving", text, "", &[("move", way)]);
            }
            let silent = sound::silent_moments(p);
            if matches!(item.body, ItemBody::Text(_))
                && silent.iter().any(|at| (at - item.start).abs() < 0.2)
            {
                list.add(120, "add_sounds", "Add a sound", "when text lands", &[]);
            }
        }
        _ => {}
    }
}

/// What can be done to a clip of the main video.
fn clip_steps(list: &mut List, scene: &Scene, said: Option<&Said>, item: &Item, clip: &Clip) {
    let p = scene.project;
    let (from, to) = (format!("{:.2}", item.start), format!("{:.2}", item.end()));
    let range: &[(&str, &str)] = &[("from", &from), ("to", &to)];
    let face = p.faces.get(&clip.asset).is_some_and(|f| !f.is_empty());
    if face && clip.mask.is_none() && p.canvas.backdrop.is_none() {
        list.add(134, "blur_background", "Blur the background", "", range);
    }
    if face && look::skin(item).is_none() {
        list.add(
            133,
            "smooth_skin",
            "Smooth the skin",
            "",
            &[("clips", "this")],
        );
    }
    if (clip.speed - 1.0).abs() < 0.01 {
        let quiet = said.is_none_or(|said| {
            let mut words = said.words.words.iter();
            !words.any(|w| w.start < item.end() && w.end > item.start)
        });
        let detail = format!("{} of it", seconds(item.duration));
        if !quiet {
            // Faster than this nobody follows somebody who talks.
            let faster = [range, &[("speed", "1.3")]].concat();
            list.add(132, "speed_up", "Speed this up", "", &faster);
        } else if item.duration > 6.0 {
            list.add(130, "speed_up", "Speed this up", detail, range);
            list.add(124, "slow_motion", "Slow this down", "", range);
        } else {
            list.add(130, "slow_motion", "Slow this down", detail, range);
            list.add(124, "speed_up", "Speed this up", "", range);
        }
        if quiet {
            list.add(116, "reverse", "Play it backwards", "", range);
        }
    }
    if scene.at > item.start + 0.1 && scene.at < item.end() - 0.1 {
        let at = format!("{:.2}", scene.at);
        let when = format!("at {}", super::clock(scene.at));
        list.add(122, "freeze", "Freeze the picture", when, &[("at", &at)]);
    }
    let soft = blend(p, TransitionKind::Crossfade);
    if clip.transition.is_none() && ops::one_cut(p, &item.id, Some(&soft)).cuts > 0 {
        list.add(
            118,
            "transition",
            "Add a transition",
            "",
            &[("kind", "crossfade"), ("at", &from)],
        );
    }
}
