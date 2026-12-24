//! The microphone in the prompt box: speak the request, read what was heard, then send it. It is
//! listened to on this computer and never uploaded.
use veecut_engine::{generate::Stop, sound::record::Recording, style::Style, transcribe};

use super::super::*;
use super::Says;
use crate::{icons::Icon, kit};

/// A request is a sentence or two. Then it writes down what it has.
const LONGEST: f64 = 90.0;

#[derive(Default)]
pub(super) enum Voice {
    #[default]
    Off,
    /// The microphone takes a moment, and the first time the system asks for leave.
    Opening(Job<Recording>),
    Listening(Recording),
    /// What was said becomes words.
    Reading(Job<String>),
    /// The speech model is on its way.
    Fetching(Job<()>),
}

impl Voice {
    pub fn busy(&self) -> bool {
        !matches!(self, Self::Off)
    }
}

impl super::Ask {
    /// The microphone, or what comes after it, has the box and its keys.
    pub(in crate::app) fn listens(&self) -> bool {
        self.voice.busy()
    }

    /// Escape, or Cancel. False when it does not listen.
    pub(in crate::app) fn stop_voice(&mut self) -> bool {
        if !self.voice.busy() {
            return false;
        }
        // Dropped, a job is cancelled and a recording leaves no file.
        self.voice = Voice::Off;
        self.edit();
        true
    }
}

/// A folder that goes away with VeeCut. Other accounts on this computer cannot look into it, as
/// they can into the system's own one on Linux.
pub(super) fn private_folder() -> Result<tempfile::TempDir> {
    let mut folder = tempfile::Builder::new();
    folder.prefix("veecut-said-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        folder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    (folder.tempdir()).context("There is no place for the recording")
}

/// The words in the recording `wav`, which goes away.
pub(super) fn words_in(
    wav: &Path,
    language: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<String> {
    let heard = transcribe::transcribe_if_ready(wav, language, progress, cancel);
    let _ = std::fs::remove_file(wav);
    let heard = heard?.context("The speech model is missing. Press the microphone again.")?;
    let words: Vec<&str> = heard.words.iter().map(|word| word.text.trim()).collect();
    let words = words.join(" ");
    let words = words.trim().trim_end_matches('.');
    // Whisper writes what it hears in silence in brackets.
    let silence = words.is_empty() || words.starts_with(['[', '(']);
    anyhow::ensure!(
        !silence,
        "I didn't hear any words. Try again, closer to the microphone."
    );
    Ok(words.into())
}

impl Studio {
    pub(super) fn voice_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .add(kit::tool(Icon::MICROPHONE, "Say it"))
            .on_hover_text("Stays on this computer")
            .clicked()
        {
            self.start_voice(ui.ctx());
        }
    }

    fn start_voice(&mut self, ctx: &egui::Context) {
        if self.browse.audio.record.running() {
            self.post_status(StatusKind::Warning, "Your voice-over is being recorded.");
            return;
        }
        if let Some(bytes) = transcribe::model_size() {
            self.ask.says = Some(Says::VoiceModel(bytes));
            return;
        }
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        let there = |folder: &tempfile::TempDir| folder.path().is_dir();
        if !self.ask.folder.as_ref().is_some_and(there) {
            match private_folder() {
                Ok(folder) => self.ask.folder = Some(folder),
                Err(error) => return self.post_status(StatusKind::Warning, format!("{error:#}")),
            }
        }
        let folder = self.ask.folder.as_ref().expect("it was made above");
        let wav = folder.path().join("said.wav");
        self.ask.voice = Voice::Opening(Job::spawn(move |_| Recording::start(&wav, None)));
    }

    pub(in crate::app) fn fetch_voice_model(&mut self) {
        self.ask.voice = Voice::Fetching(Job::spawn_cancellable(|progress, stop| {
            transcribe::fetch_model(progress, stop)
        }));
    }

    pub(in crate::app) fn poll_voice(&mut self, ctx: &egui::Context) {
        let mut done = false;
        let problem = match &mut self.ask.voice {
            Voice::Off => return,
            Voice::Opening(job) => match job.finished() {
                Some(Ok(recording)) => {
                    self.ask.voice = Voice::Listening(recording);
                    None
                }
                other => other.and_then(Result::err),
            },
            Voice::Listening(recording) => {
                done = recording.seconds() > LONGEST;
                recording.problem()
            }
            Voice::Reading(job) => match job.finished() {
                Some(Ok(words)) => {
                    self.ask.voice = Voice::Off;
                    self.type_in(&words, ctx);
                    None
                }
                other => other.and_then(Result::err),
            },
            Voice::Fetching(job) => match job.finished() {
                Some(Ok(())) => {
                    self.ask.voice = Voice::Off;
                    self.post_status(
                        StatusKind::Success,
                        "Ready. Press the microphone and speak.",
                    );
                    None
                }
                other => other.and_then(Result::err),
            },
        };
        if let Some(problem) = problem {
            self.ask.voice = Voice::Off;
            self.post_status(StatusKind::Warning, problem);
        } else if done {
            self.read_voice();
        }
        ctx.request_repaint_after(Duration::from_millis(80));
    }

    /// Ends the recording and turns it into words.
    fn read_voice(&mut self) {
        let Voice::Listening(recording) = std::mem::take(&mut self.ask.voice) else {
            return;
        };
        let style = Style::load(&self.workspace.style_path());
        let language = style.map_or_else(|_| "auto".into(), |style| style.language);
        self.ask.voice = Voice::Reading(Job::spawn_cancellable(move |progress, stop| {
            let take = recording.stop()?;
            words_in(&take.path, &language, progress, stop)
        }));
    }

    /// The field while it listens: what it is doing, how loud it is, Cancel and Done.
    pub(super) fn dictation_ui(&mut self, ui: &mut egui::Ui) {
        let key = |ui: &egui::Ui, key| {
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
        };
        let (mut stop, mut done) = (false, false);
        let size = egui::vec2(ui.available_width(), super::REST - 18.0);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            let listening = matches!(self.ask.voice, Voice::Listening(_));
            if listening {
                let check = kit::primary_icon(Icon::CHECK, "Done");
                done = kit::tip(ui.add(check), "Done", "↩").clicked() || key(ui, egui::Key::Enter);
            }
            stop |= ui.add(kit::quiet("Cancel")).clicked();
            ui.with_layout(
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| match &self.ask.voice {
                    Voice::Listening(recording) => {
                        meter(ui, recording.level());
                        let clock = crate::timeline::format_clock(recording.seconds());
                        ui.label(egui::RichText::new(clock).monospace());
                        ui.add(egui::Label::new("Say what should change").truncate());
                    }
                    other => {
                        theme::busy(ui);
                        let line = match other {
                            Voice::Opening(_) => "Opening the microphone…",
                            Voice::Reading(_) => "Writing down what you said…",
                            Voice::Fetching(job) => job.latest(),
                            _ => "",
                        };
                        ui.add(egui::Label::new(line).truncate());
                    }
                },
            );
        });
        if stop {
            self.ask.stop_voice();
        } else if done {
            self.read_voice();
        }
    }
}

/// A red light and how loud it is, as a row of bars that fill up.
fn meter(ui: &mut egui::Ui, level: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(76.0, 28.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.left_center() + egui::vec2(12.0, 0.0), 5.0, theme::BAD);
    // Falls slowly, so that it can be read. Speech is mostly below a third of full scale.
    let id = ui.scope_id().with("loud");
    let old = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(0.0);
    let loud = (level * 3.0).sqrt().min(1.0).max(old - 0.06);
    ui.data_mut(|data| data.insert_temp(id, loud));
    for bar in 0..8 {
        let on = loud * 8.0 > bar as f32 + 0.5;
        let height = 5.0 + 2.0 * bar as f32;
        let at = egui::pos2(rect.left() + 27.0 + 6.0 * bar as f32, rect.center().y);
        let color = if on {
            theme::ACCENT
        } else {
            theme::LINE_STRONG
        };
        painter.rect_filled(
            egui::Rect::from_center_size(at, egui::vec2(3.0, height)),
            1.5,
            color,
        );
    }
}
