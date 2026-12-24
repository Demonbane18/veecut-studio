//! The next steps a creator would want for this edit, from what is there and what is missing.

use super::said::Said;
use super::{Inputs, Scene, Suggestion, captions, cuts, picture, quote, seconds, sound, text};
use crate::project::{
    CaptionMode, CaptionStyle, Item, ItemBody, LookPreset, Project, TextPreset, TrackKind,
    VideoKind,
};
use crate::recipes::{count, speakers};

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
}

fn texts(p: &Project) -> impl Iterator<Item = (&Item, TextPreset)> {
    p.tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Text && !track.hidden)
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
    if p.main().items.is_empty() {
        return Vec::new();
    }
    let kind = p.kind;
    let mut list = List(Vec::new());
    let talks = !speakers(p).is_empty();
    let on_camera = cuts::on_camera(p) && kind != Tutorial;
    let said = scene.said();
    let captioned = captions::shown(p);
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
        && let Some(line) = said.as_ref().and_then(text::best_hook)
    {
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
            Explainer | Vlog | Promo => 86,
            TalkingHeadShort | Clips | Documentary => 72,
            _ => 38,
        };
        let detail = if talks { "quieter while you talk" } else { "" };
        list.add(rank, "add_music", "Add music", detail, &[]);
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
            list.add(66, "punch_ins", "Add punch-ins", "zooms as you talk", &[]);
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
    selected(&mut list, scene, said.as_ref(), captioned);

    list.0.retain(|item| {
        let kinds = super::find(item.suggestion.action).map_or(&[][..], |a| a.kinds);
        kinds.is_empty() || kinds.contains(&kind)
    });
    list.0.sort_by_key(|item| std::cmp::Reverse(item.rank));
    let mut out: Vec<Suggestion> = Vec::new();
    for item in list.0 {
        // One chip per action: the best one.
        if out.len() < limit && !out.iter().any(|s| s.action == item.suggestion.action) {
            out.push(item.suggestion);
        }
    }
    out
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

/// What the selected item is for comes before everything else.
fn selected(list: &mut List, scene: &Scene, said: Option<&Said>, captioned: bool) {
    let p = scene.project;
    let Some((track, item)) = scene.selection.iter().find_map(|id| {
        let (ti, ii) = p.find(id)?;
        Some((&p.tracks[ti], &p.tracks[ti].items[ii]))
    }) else {
        return;
    };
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
        }
        (ItemBody::Clip(clip), TrackKind::Main) => {
            let (from, to) = (format!("{:.2}", item.start), format!("{:.2}", item.end()));
            let quiet = said.is_none_or(|said| {
                !said
                    .words
                    .words
                    .iter()
                    .any(|w| w.start < item.end() && w.end > item.start)
            });
            let range: &[(&str, &str)] = &[("from", &from), ("to", &to)];
            if quiet && (clip.speed - 1.0).abs() < 0.01 {
                let detail = format!("{} of it", seconds(item.duration));
                if item.duration > 6.0 {
                    list.add(130, "speed_up", "Speed this up", detail, range);
                    list.add(124, "slow_motion", "Slow this down", "", range);
                } else {
                    list.add(130, "slow_motion", "Slow this down", detail, range);
                    list.add(124, "speed_up", "Speed this up", "", range);
                }
            }
        }
        (ItemBody::Text(_), _) if !sound::silent_moments(p).is_empty() => {
            list.add(130, "add_sounds", "Add a sound", "when text lands", &[]);
        }
        _ => {}
    }
}
