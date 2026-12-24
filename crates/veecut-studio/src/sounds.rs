//! Music and the built-in sounds, on the Audio tab.

use super::*;
use crate::{icons::Icon, kit};
use veecut_engine::{
    recipes,
    sfx::{self, KitSound, Sound},
};

#[derive(Default)]
pub(super) struct Sounds {
    /// The built-in sounds, made on first use.
    kit: Option<Job<Vec<KitSound>>>,
    /// The sound being played, for the reason when it cannot be.
    playing: Option<Job<()>>,
}

/// `Sound::PaneClick` as "Pane click".
fn label(sound: Sound) -> String {
    let mut label = String::new();
    for c in format!("{sound:?}").chars() {
        if c.is_uppercase() && !label.is_empty() {
            label.push(' ');
            label.extend(c.to_lowercase());
        } else {
            label.push(c);
        }
    }
    label
}

/// Plays a short WAV file to its end, apart from the preview.
fn play(path: &Path) -> Result<()> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => wav.samples().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let full = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            wav.samples::<i32>()
                .map(|sample| Ok(sample? as f32 / full))
                .collect::<Result<_>>()?
        }
    };
    let device = rodio::DeviceSinkBuilder::open_default_sink()
        .context("opening the audio output; check the system sound device")?;
    let player = rodio::Player::connect_new(device.mixer());
    player.append(rodio::buffer::SamplesBuffer::new(
        spec.channels.try_into().context("the file has no sound")?,
        spec.sample_rate
            .try_into()
            .context("the file has no sample rate")?,
        samples,
    ));
    player.sleep_until_end();
    Ok(())
}

impl Studio {
    /// Applies what `change` does to a copy of the open project, as one undo step.
    fn change(
        &mut self,
        change: impl FnOnce(&Workspace, &mut Project, &Path) -> Result<()>,
    ) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let mut next = doc.project.clone();
        match change(&self.workspace, &mut next, doc.dir()) {
            Ok(()) => self.apply(vec![Op::Set {
                path: "/".into(),
                value: json!(next),
            }]),
            Err(error) => {
                self.notice(format!("{error:#}"));
                false
            }
        }
    }

    pub(super) fn music_ui(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else {
            return;
        };
        let music = recipes::music(&doc.project).map(|asset| {
            let name = asset.path.file_name().unwrap_or(asset.path.as_os_str());
            name.to_string_lossy().into_owned()
        });
        ui.heading("Music");
        if let Some(name) = &music {
            ui.add(egui::Label::new(name).truncate())
                .on_hover_text(name);
        }
        let (mut choose, mut remove) = (false, false);
        ui.horizontal(|ui| {
            choose = ui
                .button(if music.is_some() {
                    "Change music..."
                } else {
                    "Add music..."
                })
                .on_hover_text(
                    "It plays under the whole edit, repeats when it is short, and gets quieter while someone speaks.",
                )
                .clicked();
            remove = music.is_some() && ui.button("Remove").clicked();
        });
        if choose
            && let Some(file) = rfd::FileDialog::new()
                .set_title("Choose music")
                .add_filter(
                    "Audio",
                    &["mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff"],
                )
                .pick_file()
        {
            self.set_music(&file);
        } else if remove && self.change(|_, project, _| recipes::remove_music(project)) {
            self.post_status(StatusKind::Success, "Music removed. Undo brings it back.");
        }
        ui.separator();
    }

    fn set_music(&mut self, file: &Path) {
        if self.change(|ws, project, dir| recipes::set_music(ws, project, dir, file)) {
            self.post_status(
                StatusKind::Success,
                "Music added under the whole edit. Undo removes it.",
            );
        }
    }

    /// The built-in sounds. A click plays one; its plus puts it at the playhead.
    pub(super) fn kit_ui(&mut self, ui: &mut egui::Ui) {
        let ws = self.workspace.clone();
        let files = self
            .browse
            .audio
            .sounds
            .kit
            .get_or_insert_with(|| Job::spawn(move |_| sfx::kit(&ws)));
        files.poll();
        let files = match &files.result {
            None => {
                theme::busy(ui);
                return;
            }
            Some(Err(error)) => {
                ui.label(error);
                return;
            }
            Some(Ok(files)) => files,
        };
        let mut seen = HashSet::new();
        // Loops are music, and one of the four clicks stands for all.
        let sounds: Vec<_> = files
            .iter()
            .filter(|sound| !matches!(sound.sound, Sound::Chiptune | Sound::ForestNight))
            .filter(|sound| seen.insert(sound.sound))
            .collect();
        let (mut hear, mut add) = (None, None);
        kit::card_grid(ui, sounds.len(), 1.7, None, |ui, index| {
            let sound = sounds[index];
            let name = label(sound.sound);
            let role = format!("For {}", sound.sound.role());
            let picked = kit::Card::new(&name).detail(&role).show(ui, |ui, area| {
                let icon = Icon::WAVEFORM.size(22.0);
                icon.paint(ui.painter(), area.center(), theme::TEXT_MUTED);
            });
            if picked.add {
                add = Some(sound.sound);
            } else if picked.card.clicked() {
                hear = Some(sound.path.clone());
            }
        });
        if let Some(path) = hear {
            self.browse.audio.sounds.playing = Some(Job::spawn(move |_| play(&path)));
        }
        if let Some(sound) = add {
            self.add_sound(sound);
        }
    }

    fn add_sound(&mut self, sound: Sound) {
        let at = self.playhead;
        let added = self.change(|ws, project, dir| {
            let placed = sfx::place(ws, project, dir, &[sfx::Cue { at, sound }], None)?;
            anyhow::ensure!(
                placed > 0,
                "The sound does not fit here. Move the playhead into the edit."
            );
            Ok(())
        });
        if added {
            self.post_status(
                StatusKind::Success,
                format!("{} added at {}.", label(sound), short_clock(at)),
            );
        }
    }

    /// Says why the last sound could not be played.
    pub(super) fn poll_sounds(&mut self) {
        if let Some(playing) = &mut self.browse.audio.sounds.playing
            && let Some(result) = playing.finished()
        {
            self.browse.audio.sounds.playing = None;
            if let Err(error) = result {
                self.notice(format!("Could not play the sound: {error}"));
            }
        }
    }
}

fn short_clock(at: f64) -> String {
    crate::timeline::fine_clock(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_read_as_words() {
        assert_eq!(label(Sound::Click), "Click");
        assert_eq!(label(Sound::PaneClick), "Pane click");
        assert_eq!(label(Sound::TonalPop), "Tonal pop");
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn a_sound_lands_at_the_playhead_as_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let (edit, mut project) = ws
            .create_project("Sounds", VideoKind::default(), Canvas::square())
            .unwrap();
        let still: Asset = serde_json::from_value(json!({
            "id": "still", "path": "still.png", "kind": "image", "width": 64, "height": 64,
        }))
        .unwrap();
        project.assets.push(still);
        ops::apply(&mut project, &add_clip("still".into(), 0.0)).unwrap();
        ws.save_project(&edit, &project).unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: dir.path().into(),
            project: Some(edit),
        })
        .unwrap();
        let hits = |studio: &Studio| -> Vec<f64> {
            let project = &studio.document.as_ref().unwrap().project;
            project
                .tracks
                .iter()
                .filter(|track| track.kind == TrackKind::Audio)
                .flat_map(|track| track.items.iter().map(|item| item.start))
                .collect()
        };
        studio.playhead = 1.0;
        studio.add_sound(Sound::Click);
        let [start] = hits(&studio)[..] else {
            panic!("{:?}", hits(&studio));
        };
        assert!((start - 1.0).abs() < 0.05, "{start}");
        studio.undo(false);
        assert!(hits(&studio).is_empty());
        // Past the end there is nothing to put it under.
        studio.playhead = 60.0;
        studio.add_sound(Sound::Click);
        assert!(hits(&studio).is_empty());
        assert!(
            studio
                .notices
                .first_error()
                .unwrap()
                .contains("does not fit")
        );
    }
}
