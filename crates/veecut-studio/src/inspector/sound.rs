//! Sound: of one clip, and of the whole video.
use super::*;
use veecut_engine::recipes;

/// Of a clip or a sound: how loud, how clean, and how the voice sounds.
pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &mut Item,
) -> bool {
    let (start, end, duration) = (item.start, item.end(), item.duration);
    let Some(clip) = item.clip_mut() else {
        return false;
    };
    let mut changed = false;
    if kind == TrackKind::Overlay {
        // Pictures over the video are silent until somebody wants to hear them.
        changed |= toggle(ui, "Play its sound", &mut clip.heard);
        if !clip.heard {
            return changed;
        }
    }
    let unit = Unit::PERCENT;
    changed |= slider(ui, "Volume", &mut clip.volume, 0.0..=2.0, unit, 1.0);
    changed |= toggle(ui, "Mute", &mut clip.muted);
    if kind == TrackKind::Audio {
        changed |= toggle(ui, "Quieter under speech", &mut clip.duck);
    }
    changed |= fades(ui, clip, duration);
    let asset = scene.project.asset(&clip.asset);
    let role = asset.map_or(AssetRole::Source, |asset| asset.role);
    if role == AssetRole::Music {
        let plays = recipes::music(scene.project).map(|song| &song.id) == Some(&clip.asset);
        if plays && scene.project.main().items.len() > 1 {
            ui.separator();
            let icon = Icon::MAGNET_STRAIGHT.tint(theme::ACCENT);
            if ui.button((icon, "Cut to the beat")).clicked() {
                state.wish = Some(Wish::Beat);
            }
        }
    }
    // Nobody speaks in a song or a sound effect, unless somebody said so.
    let spoken = !matches!(role, AssetRole::Music | AssetRole::Sfx);
    if !spoken && clip.clean.is_none() && clip.voice.is_none() {
        return changed;
    }
    ui.separator();
    changed |= clean(ui, scene, kind, clip);
    ui.separator();
    let voice = clip.voice;
    changed |= voices(ui, &mut clip.voice);
    if clip.voice != voice && clip.voice.is_some() {
        let from = scene.playhead.clamp(start, end);
        let from = if from + 0.5 > end { start } else { from };
        state.wish = Some(Wish::Play(from, end.min(from + 4.0)));
    }
    changed
}

/// Without a choice of its own a voice on the main track follows the whole video, which cleans it
/// up lightly.
fn clean(ui: &mut Ui, scene: &Scene, kind: TrackKind, clip: &mut Clip) -> bool {
    const LIGHT: f32 = 0.4;
    let voice = scene
        .project
        .asset(&clip.asset)
        .is_some_and(|asset| !matches!(asset.role, AssetRole::Music | AssetRole::Sfx));
    let follows = voice && kind != TrackKind::Overlay && scene.project.audio.voice_cleanup;
    let now = match clip.clean {
        None => u8::from(follows),
        Some(amount) if amount <= 0.0 => 0,
        Some(amount) if amount < 0.7 => 1,
        Some(_) => 2,
    };
    let mut level = now;
    kit::row(ui, "Clean voice", |ui| {
        kit::segments(ui, &mut level, &[(0, "Off"), (1, "Light"), (2, "Strong")]);
    });
    if level != now {
        clip.clean = match (level, follows) {
            (0, false) | (1, true) => None,
            (0, true) => Some(0.0),
            (1, false) => Some(LIGHT),
            _ => Some(1.0),
        };
    }
    level != now
}

fn voices(ui: &mut Ui, voice: &mut Option<VoiceFx>) -> bool {
    let before = *voice;
    ui.label("Voice effect");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        let all = std::iter::once(None).chain(VoiceFx::ALL.iter().copied().map(Some));
        for kind in all {
            let word = kind.map_or("None", VoiceFx::label);
            if ui.add(kit::chip(word).selected(kind == *voice)).clicked() {
                *voice = kind;
            }
        }
    });
    *voice != before
}

pub(super) fn fades(ui: &mut Ui, clip: &mut Clip, duration: f64) -> bool {
    let longest = 0.0..=duration.min(10.0);
    slider(ui, "Fade in", &mut clip.fade_in, longest.clone(), TIME, 0.0)
        | slider(ui, "Fade out", &mut clip.fade_out, longest, TIME, 0.0)
}

/// The `duck_db` of music while somebody speaks. Under a usual voice these take it down by nothing,
/// 7 and 12 dB; more than 12 is hardly to be told from 12.
const QUIETER: [(f32, &str); 3] = [(0.0, "Same"), (4.0, "A bit quieter"), (12.0, "Quieter")];

/// The one of `all` a number is nearest to.
fn nearest(value: f32, all: &[(f32, &str)]) -> f32 {
    let away = |(level, _): &&(f32, &str)| (level - value).abs();
    let nearest = all.iter().min_by(|a, b| away(a).total_cmp(&away(b)));
    nearest.map_or(value, |(level, _)| *level)
}

pub(super) fn levels(ui: &mut Ui, project: &Project, ops: &mut Vec<Op>) {
    let mut mix = project.audio.clone();
    let changed = section(ui, "Sound", true, |ui| {
        let mut ch = toggle(ui, "Clean up voices", &mut mix.voice_cleanup);
        let items = project.tracks.iter().flat_map(|track| &track.items);
        if items.filter_map(Item::clip).any(|clip| clip.duck) {
            let mut lower = nearest(mix.duck_db, &QUIETER);
            if choices(ui, "Music under speech", &mut lower, &QUIETER) {
                mix.duck_db = lower;
                ch = true;
            }
        }
        ch
    });
    if changed {
        ops.push(set("/audio", json!(mix)));
    }
}

/// How loud the finished video is: as loud as others on the web, or more.
pub(super) fn loudness(ui: &mut Ui, project: &Project, ops: &mut Vec<Op>) {
    const LOUD: [(f32, &str); 2] = [(-14.0, "Normal"), (-10.0, "Louder")];
    let mut mix = project.audio.clone();
    mix.target_lufs = nearest(mix.target_lufs, &LOUD);
    if kit::row(ui, "Loudness", |ui| {
        kit::segments(ui, &mut mix.target_lufs, &LOUD)
    }) {
        ops.push(set("/audio", json!(mix)));
    }
}
