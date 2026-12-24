//! Recording a voice-over while the picture plays: a count-in, takes, and keep or again. A take
//! is a file from its first second on, and stays one until somebody deletes it.
use super::{
    mic::{Mic, Saved},
    *,
};
use veecut_engine::sound::record::{self, Recording, Take};

/// The count-in, in seconds.
const COUNT: u64 = 3;
/// The picture has this long to start. Without it the recording begins anyway.
const PATIENCE: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(in crate::app) struct Record {
    state: State,
    takes: Vec<Kept>,
    /// The take that was just made, by its file.
    new: Option<PathBuf>,
    /// The project whose folder was searched for takes from before.
    searched: Option<u64>,
    search: Option<Job<Vec<Saved>>>,
    /// The microphone somebody chose; none is the system's own.
    microphone: Option<String>,
    /// The names of the microphones, and whether headphones are in.
    devices: Option<Job<(Vec<String>, bool)>>,
    /// Whether the video is heard while recording. Without a choice, when headphones are in.
    aloud: Option<bool>,
    /// A project with a take in it, to hear it over the picture.
    trying: Option<(PathBuf, Job<(Project, f64)>)>,
    /// The take that is heard over the picture.
    heard: Option<PathBuf>,
    error: Option<String>,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Opening(Job<Recording>),
    /// 3, 2, 1. The microphone hears, and nothing is written yet.
    Count {
        mic: Mic,
        since: Instant,
    },
    /// The picture was asked to play, and the recording begins with it.
    Cue {
        mic: Mic,
        since: Instant,
    },
    /// Recording what belongs to the edit from `at` on.
    Rolling {
        mic: Mic,
        at: f64,
        /// The picture has played to its end. The voice may go on.
        over: bool,
    },
    Saving {
        at: f64,
        job: Job<Saved>,
    },
}

/// A recording that is not in the edit.
struct Kept {
    take: Take,
    /// Where it was recorded, when that is known.
    at: Option<f64>,
    levels: Vec<f32>,
}

impl Record {
    pub fn running(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    #[cfg(test)]
    pub(super) fn counting(&self) -> bool {
        matches!(self.state, State::Count { .. })
    }

    #[cfg(test)]
    pub(super) fn loudness(&self) -> f32 {
        match &self.state {
            State::Count { mic, .. } | State::Rolling { mic, .. } => mic.loudest(),
            _ => 0.0,
        }
    }

    #[cfg(test)]
    pub(super) fn seconds(&self) -> f64 {
        match &self.state {
            State::Rolling { mic, .. } => mic.seconds(),
            _ => 0.0,
        }
    }

    #[cfg(test)]
    pub(super) fn searched(&self) -> bool {
        self.searched.is_some() && self.search.is_none()
    }

    fn mic(&mut self) -> Option<&mut Mic> {
        match &mut self.state {
            State::Count { mic, .. } | State::Cue { mic, .. } | State::Rolling { mic, .. } => {
                Some(mic)
            }
            _ => None,
        }
    }

    fn devices(&self) -> Option<&(Vec<String>, bool)> {
        self.devices.as_ref()?.result.as_ref()?.as_ref().ok()
    }

    fn aloud(&self) -> bool {
        let headphones = || self.devices().is_some_and(|(_, headphones)| *headphones);
        self.aloud.unwrap_or_else(headphones)
    }
}

/// "0:08.4"
fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0) as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

impl Studio {
    /// Starts a recording at the playhead, or ends the one that runs. The timeline's button and
    /// the one here are the same.
    pub(in crate::app) fn toggle_recording(&mut self, ctx: &egui::Context) {
        match self.browse.audio.record.state {
            State::Idle => self.start_recording(ctx),
            State::Saving { .. } => {}
            _ => self.stop_recording(),
        }
    }

    fn start_recording(&mut self, ctx: &egui::Context) {
        self.apply(inspector::take_draft(ctx));
        self.browse.audio.player.stop();
        // The prompt box gives the microphone back.
        self.ask.stop_voice();
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        let Some(doc) = &self.document else { return };
        if let Some(field) = &doc.locked {
            self.notice(document::locked_message(field));
            return;
        }
        let record = &mut self.browse.audio.record;
        (record.error, record.new) = (None, None);
        let wav = record::next_file(doc.dir());
        record.state = State::Opening(mic::open(wav, record.microphone.clone()));
        // At the end of the edit there is nothing to talk over: from the start, as Play does.
        if self.playhead >= doc.project.duration() {
            self.seek(0.0);
        }
    }

    /// Ends the recording and saves it. During the count-in there is nothing to save.
    pub(super) fn stop_recording(&mut self) {
        let record = &mut self.browse.audio.record;
        let state = std::mem::take(&mut record.state);
        let at = match state {
            State::Rolling { mic, at, .. } => {
                match mic.stop() {
                    Some(job) => record.state = State::Saving { at, job },
                    None => record.error = Some("That was too short to keep.".into()),
                }
                at
            }
            State::Count { mic, .. } | State::Cue { mic, .. } => {
                mic.cancel();
                self.playhead
            }
            State::Idle | State::Opening(_) => return,
            saving => {
                record.state = saving;
                return;
            }
        };
        self.playback.stop();
        self.seek(at);
    }

    /// Plays the picture for the recording, silent unless somebody wants to hear it.
    fn play_for_recording(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.document else { return };
        if doc.project.duration() <= 0.0 {
            return;
        }
        let mut project = doc.project.clone();
        if !self.browse.audio.record.aloud() {
            for track in &mut project.tracks {
                track.muted = true;
            }
        }
        self.timeline.reveal(self.playhead);
        self.preview_due = None;
        let mode = playback::Mode::Play;
        let size = self.preview_size;
        self.playback
            .request(&project, doc.dir(), self.playhead, size, mode, ctx);
    }

    pub(super) fn poll_record(&mut self, ctx: &egui::Context) {
        let visible = self.browse.tab == Tab::Audio && self.browse.audio.part == Part::Record;
        self.poll_takes(ctx, visible);
        let record = &mut self.browse.audio.record;
        if let Some(mic) = record.mic() {
            mic.listen(ctx);
        }
        // Space and Escape end it, wherever the pointer is, before they reach the player.
        if record.running()
            && ctx.input_mut(|input| {
                let mut pressed = |key| input.consume_key(egui::Modifiers::NONE, key);
                pressed(egui::Key::Space) | pressed(egui::Key::Escape)
            })
        {
            self.stop_recording();
        }
        let position = self.playback.position();
        let playing = self.playback.playing;
        let duration = self.document.as_ref().map_or(0.0, |d| d.project.duration());
        let record = &mut self.browse.audio.record;
        match &mut record.state {
            State::Idle => {}
            State::Opening(job) => match job.finished() {
                None => {}
                Some(Ok(recording)) => {
                    record.state = State::Count {
                        mic: Mic::new(recording),
                        since: Instant::now(),
                    };
                }
                Some(Err(error)) => {
                    record.state = State::Idle;
                    record.error = Some(error);
                }
            },
            State::Count { mic, since } => {
                if let Some(problem) = mic.problem() {
                    record.error = Some(problem);
                    record.state = State::Idle;
                } else if since.elapsed() >= Duration::from_secs(COUNT) {
                    let State::Count { mic, .. } = std::mem::take(&mut record.state) else {
                        unreachable!("it was counting");
                    };
                    let since = Instant::now();
                    record.state = State::Cue { mic, since };
                    self.play_for_recording(ctx);
                }
            }
            State::Cue { mic, since } => {
                // The first word belongs to the picture that was on screen, so both begin at once.
                if position.is_some() || !playing || since.elapsed() > PATIENCE {
                    mic.pause(false);
                    let State::Cue { mic, .. } = std::mem::take(&mut record.state) else {
                        unreachable!("it was waiting for the picture");
                    };
                    record.state = State::Rolling {
                        mic,
                        at: position.unwrap_or(self.playhead),
                        over: !playing,
                    };
                }
            }
            State::Rolling { mic, over, .. } => {
                if let Some(problem) = mic.problem() {
                    record.error = Some(problem);
                    self.stop_recording();
                } else if !playing && !*over {
                    // At its end the picture stops and the voice may finish. Stopped before, by a
                    // click on the timeline or the player's button, the recording ends too.
                    if self.playhead >= duration - 0.1 {
                        *over = true;
                    } else {
                        self.stop_recording();
                    }
                }
            }
            State::Saving { at, job } => match job.finished() {
                None => {}
                Some(result) => {
                    let at = *at;
                    record.state = State::Idle;
                    match result {
                        Ok((take, levels)) => {
                            let file = take.path.clone();
                            record.new = Some(file.clone());
                            let at = Some(at);
                            record.takes.insert(0, Kept { take, at, levels });
                            self.hear_take(&file);
                        }
                        Err(error) => record.error = Some(error),
                    }
                }
            },
        }
        if self.browse.audio.record.running() {
            self.recording_over_picture(ctx);
        }
    }

    /// Finds takes from before, and plays the one somebody wants to hear.
    fn poll_takes(&mut self, ctx: &egui::Context, visible: bool) {
        let epoch = self.epoch;
        let record = &mut self.browse.audio.record;
        if visible
            && record.searched != Some(epoch)
            && !record.running()
            && let Some(doc) = &self.document
        {
            record.searched = Some(epoch);
            let (project, dir) = (doc.project.clone(), doc.dir().to_owned());
            record.search = Some(Job::spawn(move |_| Ok(unused(&project, &dir))));
        }
        if let Some(result) = record.search.as_mut().and_then(Job::finished) {
            record.search = None;
            for (take, levels) in result.unwrap_or_default() {
                if !record.takes.iter().any(|kept| kept.take.path == take.path) {
                    let at = None;
                    record.takes.push(Kept { take, at, levels });
                }
            }
        }
        if visible {
            let devices = record.devices.get_or_insert_with(|| {
                Job::spawn(|_| {
                    // A picture of the window says nothing about the computer it is taken on.
                    if cfg!(test) || std::env::var_os("VEECUT_STUDIO_SHOTS").is_some() {
                        return Ok((vec!["Built-in microphone".into()], true));
                    }
                    Ok((record::microphones(), record::headphones() == Some(true)))
                })
            });
            devices.poll();
        }
        if let Some((_, job)) = &mut record.trying
            && let Some(result) = job.finished()
            && let Some((file, _)) = record.trying.take()
        {
            match result {
                Ok((project, at)) => {
                    let Some(doc) = &self.document else { return };
                    let long = record.takes.iter().find(|kept| kept.take.path == file);
                    let until = at + long.map_or(0.0, |kept| kept.take.seconds) + 0.3;
                    record.heard = Some(file);
                    self.playhead = at;
                    self.preview_due = None;
                    self.playback.request(
                        &project,
                        doc.dir(),
                        at,
                        self.preview_size,
                        playback::Mode::Audition { until },
                        ctx,
                    );
                }
                Err(error) => self.notice(error),
            }
        } else if record.heard.is_some() && !self.playback.playing {
            // Back to where it begins, to keep it or to say it again.
            let heard = record.heard.take();
            let at = record
                .takes
                .iter()
                .find(|k| Some(&k.take.path) == heard.as_ref());
            if let Some(at) = at.and_then(|kept| kept.at) {
                self.seek(at);
            }
        }
    }

    /// Plays a take over the picture it was made for, or stops it.
    fn hear_take(&mut self, file: &Path) {
        let record = &mut self.browse.audio.record;
        if record.heard.as_deref() == Some(file) {
            self.playback.stop();
            return;
        }
        let Some(kept) = record.takes.iter().find(|kept| kept.take.path == file) else {
            return;
        };
        let Some(doc) = &self.document else { return };
        let at = kept.at.unwrap_or(self.playhead);
        let (ws, dir) = (self.workspace.clone(), doc.dir().to_owned());
        let (mut project, take) = (doc.project.clone(), kept.take.clone());
        self.browse.audio.player.stop();
        let job = Job::spawn(move |_| {
            record::place(&ws, &mut project, &dir, &take, Some(at))?;
            Ok((project, at))
        });
        self.browse.audio.record.trying = Some((file.to_owned(), job));
    }

    /// Puts a take on the timeline, where it was recorded or at the playhead. Undo makes it a
    /// take again.
    fn keep_take(&mut self, file: &Path) {
        let record = &mut self.browse.audio.record;
        let Some(kept) = record.takes.iter().find(|kept| kept.take.path == file) else {
            return;
        };
        let (take, at) = (kept.take.clone(), kept.at.unwrap_or(self.playhead));
        if record.heard.take().is_some() {
            self.playback.stop();
        }
        self.make(&take_name(file), "Adding the recording", move |bench| {
            let project = &mut bench.project;
            let clip = record::place(bench.ws, project, bench.dir, &take, Some(at))?;
            let at = crate::timeline::fine_clock(at);
            Ok(Made {
                clip: Some(clip),
                ..Made::new(format!("Recording added at {at}."))
            })
        });
    }

    fn delete_take(&mut self, file: &Path) {
        if let Err(error) = trash::delete(file) {
            self.notice(format!("Could not delete the recording: {error}"));
            return;
        }
        let record = &mut self.browse.audio.record;
        if record.heard.as_deref() == Some(file) {
            self.playback.stop();
        }
        let record = &mut self.browse.audio.record;
        record.takes.retain(|kept| kept.take.path != file);
        if record.new.as_deref() == Some(file) {
            record.new = None;
        }
        self.post_status(StatusKind::Status, "Recording moved to the Trash.");
    }

    pub(super) fn record_ui(&mut self, ui: &mut egui::Ui) {
        scroll(ui, "record", |ui| {
            if self.browse.audio.record.running() {
                self.recording_ui(ui);
            } else {
                self.recorder_ui(ui);
            }
            self.takes_ui(ui);
        });
    }

    /// The microphone while it hears.
    fn recording_ui(&mut self, ui: &mut egui::Ui) {
        let record = &mut self.browse.audio.record;
        let (words, live, stop) = match &record.state {
            State::Opening(_) => ("Opening the microphone".to_owned(), false, "Cancel"),
            State::Count { since, .. } => {
                let left = COUNT.saturating_sub(since.elapsed().as_secs());
                (format!("Starts in {}", left.max(1)), false, "Cancel")
            }
            State::Cue { .. } => ("Starts now".to_owned(), false, "Cancel"),
            State::Rolling { mic, .. } => (clock(mic.seconds()), true, "Stop"),
            State::Idle | State::Saving { .. } => ("Saving".to_owned(), false, ""),
        };
        let opening = matches!(record.state, State::Opening(_));
        ui.horizontal(|ui| {
            if live {
                let (dot, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, theme::HOT);
            }
            ui.heading(words);
        });
        ui.add_space(4.0);
        if let Some(mic) = record.mic() {
            let color = if live { theme::HOT } else { theme::RAIL };
            mic.show(ui, 64.0, color);
        } else {
            theme::busy(ui);
        }
        ui.add_space(6.0);
        if stop.is_empty() {
            return;
        }
        let button = kit::filled((Icon::STOP, stop)).min_size(egui::vec2(120.0, 34.0));
        if ui.add(button).clicked() {
            if opening {
                record.state = State::Idle;
            } else {
                self.stop_recording();
            }
        }
    }

    /// The button that starts it, and what it was told last.
    fn recorder_ui(&mut self, ui: &mut egui::Ui) {
        let record = &mut self.browse.audio.record;
        if let Some(error) = &record.error {
            let settings = error.contains("Allow it");
            let mut open = false;
            kit::finding(ui, kit::Tone::Warn, error, |ui| {
                open = settings && ui.small_button("Open settings").clicked();
            });
            ui.add_space(4.0);
            if open {
                open_privacy();
            }
        }
        let used = self
            .document
            .as_ref()
            .map(|doc| recordings(&doc.project, doc.dir()));
        let new = record
            .new
            .clone()
            .filter(|new| !used.is_some_and(|used| used.contains(new)));
        let (mut start, mut keep) = (false, false);
        if let Some(file) = &new {
            if let Some(kept) = record.takes.iter().find(|kept| kept.take.path == *file) {
                ui.heading(format!("New take, {}", length(kept.take.seconds)));
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                keep = ui.add(kit::filled((Icon::CHECK, "Keep"))).clicked();
                start = ui.button((Icon::ARROWS_CLOCKWISE, "Again")).clicked();
            });
            ui.add_space(6.0);
        } else {
            start = record_button(ui, self.playhead).clicked();
            ui.add_space(6.0);
        }
        let mut aloud = record.aloud();
        if kit::toggle_row(ui, "Hear the video", &mut aloud).changed() {
            record.aloud = Some(aloud);
        }
        if aloud && record.devices().is_some_and(|(_, headphones)| !headphones) {
            ui.colored_label(
                theme::WARN,
                "Use headphones, or the microphone records the video too.",
            );
        }
        let names = record.devices().map(|(names, _)| names.clone());
        if let Some(names) = names.filter(|names| names.len() > 1) {
            let mut chosen = record
                .microphone
                .as_ref()
                .and_then(|chosen| names.iter().position(|name| name == chosen))
                .unwrap_or(0);
            let all: Vec<_> = names.iter().map(String::as_str).enumerate().collect();
            if kit::choice_row(ui, "Microphone", &mut chosen, &all).changed() {
                record.microphone = Some(names[chosen].clone());
            }
        }
        if keep && let Some(file) = &new {
            self.keep_take(file);
        } else if start {
            let ctx = ui.ctx().clone();
            self.toggle_recording(&ctx);
        }
    }

    fn takes_ui(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let used = recordings(&doc.project, doc.dir());
        let record = &self.browse.audio.record;
        let takes: Vec<_> = record
            .takes
            .iter()
            .filter(|kept| !used.contains(&kept.take.path))
            .collect();
        if takes.is_empty() {
            return;
        }
        title(ui, "Takes");
        let (mut hear, mut keep, mut delete) = (None, None, None);
        list(ui, |ui| {
            for kept in takes {
                let file = &kept.take.path;
                let name = take_name(file);
                let long = length(kept.take.seconds);
                let heard = (record.heard.as_ref() == Some(file)).then(|| {
                    let since = self.playhead - kept.at.unwrap_or(self.playhead);
                    (since / kept.take.seconds).clamp(0.0, 1.0) as f32
                });
                let row = kit::SoundRow::new(&name)
                    .note(&long)
                    .wave(&kept.levels)
                    .busy(self.adding(&name))
                    .color(theme::TRACK_VOICE)
                    .heard(heard)
                    .selected(record.new.as_ref() == Some(file))
                    .show(ui);
                if row.add {
                    keep = Some(file.clone());
                } else if row.card.clicked() {
                    hear = Some(file.clone());
                }
                row.card.context_menu(|ui| {
                    if kit::menu_row(ui, Icon::PLUS, "Add", "").clicked() {
                        keep = Some(file.clone());
                    }
                    if kit::menu_row(ui, Icon::TRASH, "Delete", "").clicked() {
                        delete = Some(file.clone());
                    }
                });
            }
        });
        if record.running() {
            return;
        }
        if let Some(file) = hear {
            self.hear_take(&file);
        } else if let Some(file) = keep {
            self.keep_take(&file);
        } else if let Some(file) = delete {
            self.delete_take(&file);
        }
    }

    /// The count and the time over the picture, where the person looks.
    fn recording_over_picture(&mut self, ctx: &egui::Context) {
        let Some(picture) = self.drops.picture else {
            return;
        };
        let record = &self.browse.audio.record;
        let (at, pivot) = match record.state {
            State::Count { .. } => (picture.center(), egui::Align2::CENTER_CENTER),
            State::Rolling { .. } => {
                let top = picture.center_top() + egui::vec2(0.0, 10.0);
                (top, egui::Align2::CENTER_TOP)
            }
            _ => return,
        };
        let mut stop = false;
        egui::Area::new(egui::Id::unique("recording"))
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(at)
            .show(ctx, |ui| match &record.state {
                State::Count { since, .. } => {
                    let left = COUNT.saturating_sub(since.elapsed().as_secs()).max(1);
                    let size = egui::Vec2::splat(104.0);
                    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 52.0, theme::IMAGE_BADGE);
                    let anchor = egui::Align2::CENTER_CENTER;
                    let font = theme::semibold(56.0);
                    let ink = egui::Color32::WHITE;
                    ui.painter()
                        .text(rect.center(), anchor, left.to_string(), font, ink);
                }
                State::Rolling { mic, .. } => {
                    egui::Frame::popup(ui.style())
                        .inner_margin(egui::Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let dot = egui::Vec2::splat(12.0);
                                let (dot, _) = ui.allocate_exact_size(dot, egui::Sense::hover());
                                ui.painter().circle_filled(dot.center(), 5.0, theme::HOT);
                                kit::clock(ui, &clock(mic.seconds()), theme::TEXT);
                                stop = ui.add(kit::quiet((Icon::STOP, "Stop"))).clicked();
                            });
                        });
                }
                _ => {}
            });
        if stop {
            self.stop_recording();
        }
    }
}

/// The large red button, and the moment it starts at.
fn record_button(ui: &mut egui::Ui, from: f64) -> egui::Response {
    let size = egui::vec2(ui.available_width(), 116.0);
    let (rect, button) = ui.allocate_exact_size(size, egui::Sense::click());
    button
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Record a voice-over"));
    let near = button.hovered() || button.has_focus();
    let fill = if near {
        theme::BG_HOVER
    } else {
        theme::BG_RAISED
    };
    ui.painter().rect_filled(rect, theme::CARD_RADIUS, fill);
    let center = rect.center() - egui::vec2(0.0, 20.0);
    ui.painter().circle_filled(center, 24.0, theme::HOT);
    let icon = Icon::MICROPHONE.filled(true).size(24.0);
    icon.paint(ui.painter(), center, egui::Color32::WHITE);
    let line = |down: f32| {
        let top = egui::pos2(rect.left(), rect.bottom() - down);
        egui::Rect::from_min_size(top, egui::vec2(rect.width(), 18.0))
    };
    let words = egui::RichText::new("Record").text_style(egui::TextStyle::Button);
    kit::line(ui, line(46.0), words, theme::TEXT, egui::Align::Center);
    let words = egui::RichText::new(format!("from {}", clock(from))).small();
    kit::line(
        ui,
        line(27.0),
        words,
        theme::TEXT_MUTED,
        egui::Align::Center,
    );
    kit::ring(ui, &button, rect, theme::CARD_RADIUS);
    button
}

/// "voice-over-3.wav" as "Take 3".
fn take_name(file: &Path) -> String {
    let name = file.file_stem().and_then(|name| name.to_str());
    let number = name.and_then(|name| name.strip_prefix("voice-over-"));
    number.map_or_else(|| filename(file), |number| format!("Take {number}"))
}

/// The files of a project's recorded voice-overs.
fn recordings(project: &Project, dir: &Path) -> HashSet<PathBuf> {
    let voices = project.assets.iter();
    let voices = voices.filter(|asset| asset.role == AssetRole::Voice);
    voices.map(|asset| project.asset_path(dir, asset)).collect()
}

/// Recordings in the project's folder that are not in the project: takes nobody kept, one that
/// was running when VeeCut or the computer went off.
fn unused(project: &Project, dir: &Path) -> Vec<Saved> {
    record::recover(dir);
    let used = recordings(project, dir);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("media"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = filename(path);
            name.starts_with("voice-over-") && name.ends_with(".wav") && !used.contains(path)
        })
        .collect();
    files.sort_by_key(|path| std::cmp::Reverse(mtime(path)));
    files
        .into_iter()
        .filter_map(|path| {
            let (levels, seconds) = levels(&path).ok()?;
            Some((Take { path, seconds }, levels))
        })
        .collect()
}

/// The page of the system's settings that lets an app use the microphone.
fn open_privacy() {
    let page = if cfg!(target_os = "macos") {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
    } else {
        "ms-settings:privacy-microphone"
    };
    if let Err(error) = open::that(page) {
        eprintln!("opening the microphone settings: {error}");
    }
}
