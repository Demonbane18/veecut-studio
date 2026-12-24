//! Sound: of one clip, and of the whole video.
use super::*;

/// The volume of a clip; on a sound track also how it comes, goes and gives way to speech.
pub(super) fn form(ui: &mut Ui, clip: &mut Clip, track: TrackKind, duration: f64) -> bool {
    section(ui, "Sound", true, |ui| {
        let mut ch = slider(
            ui,
            "Volume",
            &mut clip.volume,
            0.0..=2.0,
            Unit::PERCENT,
            1.0,
        );
        ch |= toggle(ui, "Mute", &mut clip.muted);
        if track == TrackKind::Audio {
            ch |= toggle(ui, "Lower while someone speaks", &mut clip.duck);
            ch |= fades(ui, clip, duration);
        }
        ch
    })
}

pub(super) fn fades(ui: &mut Ui, clip: &mut Clip, duration: f64) -> bool {
    slider(ui, "Fade in", &mut clip.fade_in, 0.0..=duration, TIME, 0.0)
        | slider(
            ui,
            "Fade out",
            &mut clip.fade_out,
            0.0..=duration,
            TIME,
            0.0,
        )
}

/// The levels of the finished sound.
pub(crate) fn mix(ui: &mut Ui, project: &Project) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_audio", |ui| {
        let mut mix = project.audio.clone();
        let changed = section(ui, "Levels", true, |ui| {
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
            let unit = Unit::new(1.0, 1, " LUFS");
            ch |= drag(
                ui,
                "Loudness",
                &mut mix.target_lufs,
                -30.0..=-6.0,
                0.1,
                unit,
            );
            let unit = Unit::new(1.0, 1, " dBTP");
            ch |= drag(ui, "Peak", &mut mix.true_peak_db, -9.0..=0.0, 0.05, unit);
            ch
        });
        if changed {
            ops.push(set("/audio", json!(mix)));
        }
    });
    finish_form(ui, ops)
}
