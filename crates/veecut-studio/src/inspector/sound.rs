//! Sound: of one clip, and of the whole video.
use super::*;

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
        changed |= toggle(ui, "Lower while someone speaks", &mut clip.duck);
    }
    changed |= fades(ui, clip, duration);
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

/// The levels of the finished sound.
pub(crate) fn mix(ui: &mut Ui, project: &Project) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_audio", |ui| levels(ui, project, &mut ops));
    finish_form(ui, ops)
}

pub(super) fn levels(ui: &mut Ui, project: &Project, ops: &mut Vec<Op>) {
    let mut mix = project.audio.clone();
    let changed = section(ui, "Sound", true, |ui| {
        let mut ch = toggle(ui, "Clean up voices", &mut mix.voice_cleanup);
        let mut lower = mix.duck_db > 0.0;
        if toggle(ui, "Lower music under speech", &mut lower) {
            mix.duck_db = if lower { 12.0 } else { 0.0 };
            ch = true;
        }
        if lower {
            let unit = Unit::DECIBELS;
            ch |= slider(ui, "Lower by", &mut mix.duck_db, 0.0..=30.0, unit, 12.0);
        }
        ch |= section(ui, "Loudness", false, |ui| {
            let (lufs, peak) = (Unit::new(1.0, 1, " LUFS"), Unit::new(1.0, 1, " dBTP"));
            let loud = &mut mix.target_lufs;
            drag(ui, "Target", loud, -30.0..=-6.0, 0.1, lufs)
                | drag(ui, "Peak", &mut mix.true_peak_db, -9.0..=0.0, 0.05, peak)
        });
        ch
    });
    if changed {
        ops.push(set("/audio", json!(mix)));
    }
}
