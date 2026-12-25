//! A microphone that is open: how loud it is, moment by moment, and the promise that whatever
//! happens to the window, what it heard is saved.
use std::collections::VecDeque;

use super::*;
use veecut_engine::sound::record::{Recording, Take};

/// Loudness is noted this often, and this many notes are kept: twelve seconds.
const NOTE: Duration = Duration::from_millis(50);
const NOTES: usize = 240;
/// A take shorter than this was a slip of the hand.
const SLIP: f64 = 0.4;
/// Louder than this the sound breaks, and below this nobody understands it.
const LOUD: f32 = 0.96;
const FAINT: f32 = 0.02;

/// A take, and how loud it is over time.
pub(super) type Saved = (Take, Vec<f32>);

pub(super) struct Mic {
    recording: Option<Recording>,
    levels: VecDeque<f32>,
    noted: Instant,
}

/// Opens the microphone called `name`, or the system's own, to record into the new file `wav`. It
/// is paused: it can be seen to hear, and nothing is written yet.
pub(super) fn open(wav: PathBuf, name: Option<String>) -> Job<Recording> {
    Job::spawn(move |_| {
        let recording = match std::env::var_os("VEECUT_STUDIO_MIC") {
            Some(sound) => Recording::of_file(&wav, Path::new(&sound))?,
            None if cfg!(test) || std::env::var_os("VEECUT_STUDIO_SHOTS").is_some() => {
                anyhow::bail!("no test and no screenshot opens a microphone")
            }
            None => Recording::start(&wav, name.as_deref())?,
        };
        recording.pause(true);
        Ok(recording)
    })
}

impl Mic {
    pub fn new(recording: Recording) -> Self {
        Self {
            recording: Some(recording),
            levels: VecDeque::new(),
            noted: Instant::now(),
        }
    }

    pub fn pause(&self, paused: bool) {
        if let Some(recording) = &self.recording {
            recording.pause(paused);
        }
    }

    pub fn seconds(&self) -> f64 {
        self.recording.as_ref().map_or(0.0, Recording::seconds)
    }

    #[cfg(test)]
    pub fn loudest(&self) -> f32 {
        self.levels.iter().copied().fold(0.0, f32::max)
    }

    /// What is wrong with it, for the person to read.
    pub fn problem(&self) -> Option<String> {
        self.recording.as_ref()?.problem()
    }

    /// Ends it and saves what it heard, away from the window. None when that was nothing.
    pub fn stop(mut self) -> Option<Job<Saved>> {
        let recording = self.recording.take()?;
        (recording.seconds() >= SLIP).then(|| {
            Job::spawn(move |_| {
                let take = recording.stop()?;
                // Without its picture it is still a take.
                let levels = levels(&take.path).map_or_else(|_| Vec::new(), |found| found.0);
                Ok((take, levels))
            })
        })
    }

    /// Ends it and keeps nothing.
    pub fn cancel(mut self) {
        self.recording = None;
    }

    /// Notes how loud it is now. Call it every frame.
    pub fn listen(&mut self, ctx: &egui::Context) {
        let Some(recording) = &self.recording else {
            return;
        };
        if self.noted.elapsed() >= NOTE {
            self.noted = Instant::now();
            self.levels.push_back(recording.level());
            if self.levels.len() > NOTES {
                self.levels.pop_front();
            }
        }
        ctx.request_repaint_after(NOTE);
    }

    /// The last seconds as bars, the newest at the right, and a word when it is too loud or too
    /// quiet.
    pub fn show(&self, ui: &mut egui::Ui, height: f32, color: egui::Color32) {
        const STEP: f32 = 4.0;
        let size = egui::vec2(ui.available_width(), height);
        let (rect, meter) = ui.allocate_exact_size(size, egui::Sense::hover());
        meter.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Meter, true, "Loudness"));
        ui.painter()
            .rect_filled(rect, theme::CARD_RADIUS, theme::BG_PRESSED);
        let bars = ((rect.width() - 16.0) / STEP) as usize;
        for (index, level) in self.levels.iter().rev().take(bars).enumerate() {
            // Speech is quiet as a number and loud to the ear.
            let tall = level.sqrt() * (rect.height() - 12.0);
            let at = rect.right() - 8.0 - index as f32 * STEP;
            let bar = egui::Rect::from_center_size(
                egui::pos2(at, rect.center().y),
                egui::vec2(2.0, tall.max(2.0)),
            );
            let ink = if *level >= LOUD { theme::BAD } else { color };
            ui.painter().rect_filled(bar, 1, ink);
        }
        let lately = || self.levels.iter().rev().take(60).copied();
        let most = lately().fold(0.0, f32::max);
        let hint = if lately().filter(|level| *level >= LOUD).count() > 2 {
            "Too loud. Move back a little."
        } else if self.levels.len() >= 60 && most < FAINT {
            "Too quiet. Come closer."
        } else {
            return;
        };
        ui.colored_label(theme::WARN, hint);
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        if let Some(recording) = self.recording.take()
            && recording.seconds() >= SLIP
        {
            // The project was closed, or the window. The file is offered when it opens again.
            let _ = recording.stop();
        }
    }
}
