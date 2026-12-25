//! "My voice": twenty seconds of the person reading something aloud, and their word that the
//! voice is theirs. The recording stays on this computer.
use super::{
    mic::{Mic, Saved},
    *,
};
use veecut_engine::{config, sound::record::Recording, speak};

/// What the engine calls it.
pub(super) const NAME: &str = "My voice";
const ID: &str = "zonos/my-voice";
/// As long as reading the text takes, and what the engine needs at least.
const ENOUGH: f64 = 20.0;
const LEAST: f64 = 11.0;

const FILIPINO: &str = "Magandang araw! Ito ang boses ko, at ito ang maririnig ninyo sa mga video ko. Kaninang umaga, bumili ako ng kape at pandesal, tapos naglakad ako papunta sa palengke. Ang ganda ng panahon at ang daming tao. Marami akong gustong ikuwento sa inyo, kaya makinig kayo hanggang sa dulo.";
const ENGLISH: &str = "Good morning! This is my voice, and it is the one you will hear in my videos. Earlier today I bought coffee and fresh bread, and then I walked to the market. The weather was lovely and there were people everywhere. I have so many stories to tell you, so stay with me until the end.";

pub(in crate::app) struct Own {
    /// The person says the voice is their own.
    consent: bool,
    filipino: bool,
    state: State,
    error: Option<String>,
    delete: bool,
}

enum State {
    Idle,
    Opening(Job<Recording>),
    Reading(Mic),
    Saving(Job<Saved>),
    /// A recording, or a file somebody chose, to hear and to keep.
    Done {
        file: PathBuf,
        seconds: f64,
    },
    Keeping(Job<()>),
}

/// Where the recording is until it is kept.
fn scratch() -> PathBuf {
    config::home().join("voices/.take.wav")
}

impl Drop for Own {
    fn drop(&mut self) {
        if let State::Reading(mic) = std::mem::replace(&mut self.state, State::Idle) {
            mic.cancel();
        }
        // It is the person's voice: nothing of it stays that they did not save.
        let _ = std::fs::remove_file(scratch());
    }
}

impl Studio {
    pub(super) fn open_own_voice(&mut self) {
        self.browse.audio.player.stop();
        self.browse.audio.voice.own = Some(Own {
            consent: false,
            filipino: true,
            state: State::Idle,
            error: None,
            delete: false,
        });
    }

    pub(super) fn poll_own_voice(&mut self) {
        let Some(own) = &mut self.browse.audio.voice.own else {
            return;
        };
        match &mut own.state {
            State::Opening(job) => match job.finished() {
                None => {}
                Some(Ok(recording)) => {
                    let mic = Mic::new(recording);
                    mic.pause(false);
                    own.state = State::Reading(mic);
                }
                Some(Err(error)) => {
                    own.state = State::Idle;
                    own.error = Some(error);
                }
            },
            State::Reading(mic) => {
                if let Some(problem) = mic.problem() {
                    own.error = Some(problem);
                    self.end_reading();
                }
            }
            State::Saving(job) => match job.finished() {
                None => {}
                Some(Ok((take, _))) => {
                    let (file, seconds) = (take.path, take.seconds);
                    own.state = State::Done { file, seconds };
                }
                Some(Err(error)) => {
                    own.state = State::Idle;
                    own.error = Some(error);
                }
            },
            State::Keeping(job) => match job.finished() {
                None => {}
                Some(Ok(())) => {
                    self.browse.audio.voice.own = None;
                    self.browse.audio.voice.choose(ID);
                    self.post_status(StatusKind::Success, "Your voice is ready to use.");
                }
                Some(Err(error)) => {
                    own.state = State::Idle;
                    own.error = Some(error);
                }
            },
            State::Idle | State::Done { .. } => {}
        }
    }

    fn end_reading(&mut self) {
        let Some(own) = &mut self.browse.audio.voice.own else {
            return;
        };
        if let State::Reading(mic) = std::mem::replace(&mut own.state, State::Idle) {
            match mic.stop() {
                Some(job) => own.state = State::Saving(job),
                None => own.error = Some("That was too short.".into()),
            }
        }
    }

    pub(super) fn own_voice_dialog(&mut self, ctx: &egui::Context) {
        let Some(own) = &mut self.browse.audio.voice.own else {
            return;
        };
        let known = speak::my_voice();
        let player = &self.browse.audio.player;
        let idle = matches!(own.state, State::Idle);
        let (mut start, mut stop, mut keep, mut choose) = (false, false, false, false);
        let (mut hear, mut delete) = (None, false);
        if let State::Reading(mic) = &mut own.state {
            mic.listen(ctx);
        }
        let dialog = kit::dialog(ctx, NAME, 440.0, |ui| {
            if let Some(error) = &own.error {
                kit::finding(ui, kit::Tone::Warn, error, |_| {});
                ui.add_space(4.0);
            }
            if let Some(file) = known.as_ref().filter(|_| idle) {
                let row = kit::SoundRow::new("Your saved voice")
                    .under("Stays on this computer")
                    .color(theme::TRACK_STICKER)
                    .heard(heard(player, "own", ENOUGH))
                    .without_plus();
                if row.show(ui).card.clicked() {
                    hear = Some(file.clone());
                }
                ui.add_space(6.0);
            }
            let words = "This is my own voice, and VeeCut may copy it for my videos";
            ui.add_enabled(idle, egui::Checkbox::new(&mut own.consent, words));
            ui.add_space(6.0);
            match &own.state {
                State::Done { file, seconds } => {
                    let long = length(*seconds);
                    let row = kit::SoundRow::new("Your recording")
                        .note(&long)
                        .under("Listen before you save it")
                        .color(theme::TRACK_STICKER)
                        .heard(heard(player, "own", *seconds))
                        .without_plus();
                    if row.show(ui).card.clicked() {
                        hear = Some(file.clone());
                    }
                }
                State::Keeping(_) | State::Saving(_) | State::Opening(_) => {
                    theme::busy(ui);
                }
                State::Idle | State::Reading(_) => {
                    let all = [(true, "Filipino"), (false, "English")];
                    kit::segments(ui, &mut own.filipino, &all);
                    ui.add_space(4.0);
                    let text = if own.filipino { FILIPINO } else { ENGLISH };
                    egui::Frame::new()
                        .fill(theme::BG_PRESSED)
                        .corner_radius(theme::CARD_RADIUS)
                        .inner_margin(14)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let text = egui::RichText::new(text).size(16.0).line_height(Some(24.0));
                            ui.add(egui::Label::new(text).wrap());
                        });
                }
            }
            if let State::Reading(mic) = &own.state {
                ui.add_space(6.0);
                mic.show(ui, 40.0, theme::HOT);
                ui.add_space(4.0);
                let part = (mic.seconds() / ENOUGH).min(1.0) as f32;
                kit::progress(ui, Some(part));
            }
            kit::buttons(ui, |ui| match &own.state {
                State::Idle => {
                    let record = kit::filled((Icon::MICROPHONE, "Read it aloud"));
                    start = ui.add_enabled(own.consent, record).clicked();
                    let file = egui::Button::new((Icon::FILE_AUDIO, "Choose a file"));
                    choose = ui.add_enabled(own.consent, file).clicked();
                    if known.is_some() {
                        if own.delete {
                            delete = ui.button((Icon::TRASH, "Really delete")).clicked();
                        } else {
                            own.delete = ui.button((Icon::TRASH, "Delete")).clicked();
                        }
                    }
                }
                State::Reading(mic) => {
                    let read = mic.seconds();
                    let words = if read < LEAST { "Keep reading" } else { "Done" };
                    let button = kit::filled((Icon::STOP, words));
                    stop = ui.add_enabled(read >= LEAST, button).clicked();
                }
                State::Done { .. } => {
                    keep = ui.add(kit::filled((Icon::CHECK, "Save"))).clicked();
                    start = ui.button((Icon::ARROWS_CLOCKWISE, "Again")).clicked();
                }
                State::Opening(_) | State::Saving(_) | State::Keeping(_) => {}
            });
        });
        if dialog.close {
            self.browse.audio.player.stop();
            self.browse.audio.voice.own = None;
            return;
        }
        if let Some(file) = hear {
            self.hear("own", Heard::File(file), ctx);
            return;
        }
        if start || keep || delete {
            self.browse.audio.player.stop();
        }
        let Some(own) = &mut self.browse.audio.voice.own else {
            return;
        };
        if start {
            own.error = None;
            own.state = State::Opening(mic::open(scratch(), None));
        } else if stop {
            self.end_reading();
        } else if keep {
            let consent = own.consent;
            if let State::Done { file, .. } = &own.state {
                let file = file.clone();
                let save = move |_: &mut dyn FnMut(&str)| speak::save_my_voice(&file, consent);
                own.state = State::Keeping(Job::spawn(save));
            }
        } else if choose {
            let file = rfd::FileDialog::new()
                .set_title("Choose a recording of your voice")
                .add_filter("Sound", MEDIA_EXTENSIONS)
                .pick_file();
            if let Some(file) = file {
                own.error = None;
                let seconds = 0.0;
                own.state = State::Done { file, seconds };
            }
        } else if delete {
            own.delete = false;
            match speak::remove_my_voice() {
                Ok(()) => {
                    self.browse.audio.voice.refresh();
                    self.post_status(StatusKind::Success, "Your voice is deleted.");
                }
                Err(error) => own.error = Some(format!("{error:#}")),
            }
        }
    }
}
