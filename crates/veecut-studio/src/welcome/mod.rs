//! The start screen: one box that takes files, a script or a wish and makes the first cut, the
//! kinds of video under it, and the projects. `files.rs` reads what is given, `words.rs` what is
//! typed, `give.rs` draws the box, `run.rs` does the work and `projects.rs` has the projects.

use veecut_engine::{
    config::Config,
    generate, media,
    recipes::{self, EditReport, EditRequest, ExplainerMotion},
    sfx::Bed,
    speak::{self, NeedsCredits, NeedsDownload, Voice},
    style::Pace,
    transcribe,
};

use super::*;
use crate::{icons::Icon, kit, services::style_title};

mod empty;
mod files;
mod give;
pub(crate) mod kinds;
mod pictures;
mod projects;
mod run;
mod words;

pub(super) use files::usable;
use files::{Files, Part};
use pictures::Pictures;
pub(super) use projects::{BIN, ProjectCard, Thumbnail, on_card, project_cards, to_bin};

/// What somebody has to agree to before a voice reads the script.
#[derive(Clone)]
pub(super) enum VoiceNeed {
    Download(NeedsDownload),
    Credits(NeedsCredits),
}

impl VoiceNeed {
    fn of(error: &anyhow::Error) -> Option<Self> {
        let download = error.downcast_ref().cloned().map(Self::Download);
        download.or_else(|| error.downcast_ref().cloned().map(Self::Credits))
    }
}

/// Work on a worker thread that may report progress lines and ends with a result.
pub(super) struct Job<T> {
    rx: mpsc::Receiver<Message<T>>,
    /// The latest progress line.
    line: Option<String>,
    started: Instant,
    /// Set once the work has ended.
    pub(super) result: Option<Result<T, String>>,
    cancel: generate::Stop,
}

enum Message<T> {
    Line(String),
    Done(Result<T, String>),
}

/// Work that nobody waits for any more stops: a download for a project that was closed.
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.stop();
    }
}

impl<T: Send + 'static> Job<T> {
    pub(super) fn spawn(
        work: impl FnOnce(&mut dyn FnMut(&str)) -> Result<T> + Send + 'static,
    ) -> Self {
        Self::spawn_cancellable(move |progress, _| work(progress))
    }

    /// Runs `work` with the flag Cancel sets, so it can check it between progress lines.
    pub(super) fn spawn_cancellable(
        work: impl FnOnce(&mut dyn FnMut(&str), &generate::Stop) -> Result<T> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = generate::Stop::default();
        let flag = cancel.clone();
        thread::spawn(move || {
            let lines = tx.clone();
            let result = work(
                &mut |line: &str| {
                    let _ = lines.send(Message::Line(line.to_owned()));
                    crate::wake();
                },
                &flag,
            )
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(Message::Done(result));
            crate::wake();
        });
        Job {
            rx,
            line: None,
            started: Instant::now(),
            result: None,
            cancel,
        }
    }

    pub(super) fn cancel(&self) {
        self.cancel.stop();
    }

    /// The last progress line.
    pub(super) fn latest(&self) -> &str {
        self.line.as_deref().unwrap_or_default()
    }

    pub(super) fn cancelling(&self) -> bool {
        self.cancel.is_stopped()
    }

    /// What the work does now, `doing` until it says something, how far it is, and a way to stop
    /// it.
    pub(super) fn show(&self, ui: &mut egui::Ui, doing: &str) {
        let stopping = self.cancelling();
        let line = self.line.as_deref();
        ui.horizontal(|ui| {
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                let stop = kit::quiet((Icon::STOP, "Stop"));
                if ui.add_enabled(!stopping, stop).clicked() {
                    self.cancel();
                }
                let left = egui::Layout::left_to_right(egui::Align::Center);
                ui.with_layout(left, |ui| {
                    let words = if stopping {
                        "Stopping".to_owned()
                    } else {
                        line.map_or_else(|| doing.to_owned(), run::step)
                    };
                    ui.add(egui::Label::new(words).truncate());
                });
            });
        });
        kit::progress(ui, line.and_then(line_fraction));
    }

    /// Collects new progress lines and, once the work has ended, its result.
    pub(super) fn poll(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(Message::Line(line)) => self.line = Some(line),
                Ok(Message::Done(result)) => self.result = Some(result),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.result.is_none() {
                        self.result = Some(Err("It stopped unexpectedly.".into()));
                    }
                    break;
                }
            }
        }
    }

    /// [`Job::poll`], then hands over the result once there is one. Drop the job after.
    pub(super) fn finished(&mut self) -> Option<Result<T, String>> {
        self.poll();
        self.result.take()
    }
}

/// How far a progress line says it is, as 0 to 1: "Model download 40%", "Speaking 2 of 9".
fn line_fraction(line: &str) -> Option<f32> {
    let number = |words: &str| -> Option<f32> {
        let from = words.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        words[from..].parse().ok()
    };
    let part = if let Some((head, _)) = line.rsplit_once('%') {
        number(head)? / 100.0
    } else {
        let (done, all) = line.rsplit_once(" of ")?;
        let all: f32 = all.split_whitespace().next()?.parse().ok()?;
        (number(done)? - 1.0) / all
    };
    (0.0..=1.0).contains(&part).then_some(part)
}

/// What a first cut needs that this computer lacks, from the engine's own checks.
pub(super) struct Readiness {
    /// Missing programs, each as the engine's fix.
    tools: Vec<String>,
    /// Why speech to text cannot run, when it cannot.
    pub(super) speech: Option<String>,
    /// Said before starting when the first transcription downloads a speech model.
    pub(super) download: Option<String>,
}

/// How `transcribe::status()` marks the provider used when config.toml names none.
const DEFAULT_PROVIDER: &str = " (used by default)";

impl Readiness {
    /// Runs the engine's checks. They search the disk for programs, so call this off the UI
    /// thread.
    pub(super) fn check() -> Self {
        let provider = Config::load()
            .map(|config| config.transcribe.provider)
            .unwrap_or_default();
        Self::new(
            media::ffmpeg(),
            media::ffprobe(),
            &transcribe::status(),
            &provider,
        )
    }

    /// `speech` holds `transcribe::status()` lines, "<provider>: <state>"; `provider` is
    /// `[transcribe] provider` from config.toml.
    fn new(
        ffmpeg: Result<PathBuf>,
        ffprobe: Result<PathBuf>,
        speech: &[String],
        provider: &str,
    ) -> Self {
        let mut ready = Readiness {
            tools: [ffmpeg, ffprobe]
                .into_iter()
                .filter_map(Result::err)
                .map(|error| format!("{error:#}"))
                .collect(),
            speech: None,
            download: None,
        };
        let named = format!("{provider}:");
        let line = speech.iter().find(|line| match provider {
            "groq" | "local" => line.starts_with(&named),
            _ => line.ends_with(DEFAULT_PROVIDER),
        });
        if let Some(line) = line {
            let state = line
                .split_once(": ")
                .map_or(line.as_str(), |(_, state)| state)
                .trim_end_matches(DEFAULT_PROVIDER);
            if !state.starts_with("ready") {
                ready.speech = Some(format!("Speech to text cannot run: {state}"));
            } else if state.contains(" downloads ") {
                let size = state
                    .split_once("(about ")
                    .and_then(|(_, rest)| rest.split_once(')'))
                    .map_or(String::new(), |(size, _)| format!(" (about {size})"));
                ready.download = Some(format!(
                    "The first time, VeeCut downloads a speech model{size}, so it takes longer."
                ));
            }
        }
        ready
    }
}

/// What is in the box, and what becomes of it.
pub(super) struct Start {
    files: Files,
    /// A script, lines for the screen, lyrics, or a wish.
    words: String,
    read: words::Read,
    /// Goes up with every change of the words.
    revision: u64,
    /// The kind somebody chose. Otherwise it follows from what is in the box.
    kind: Option<VideoKind>,
    /// The kind VeeCut chose for these files.
    guess: Option<(Vec<PathBuf>, Job<VideoKind>)>,
    options: Options,
    pictures: Pictures,
    /// The voices that can read the words of this revision, the best one first.
    voices: Option<(u64, Job<Vec<Voice>>)>,
    /// What waits in the workspace's `inbox/`.
    inbox: Vec<(PathBuf, InboxKind)>,
    /// The song in `my-sounds/music`, which a video cut to music takes when it gets none.
    own_song: Option<PathBuf>,
    sample: Option<Job<PathBuf>>,
    /// VeeCut is fetching an ffmpeg of its own.
    ffmpeg: Option<Job<()>>,
    work: Option<run::Work>,
    /// Why the last first cut failed, until the next try.
    error: Option<String>,
    /// What the voice needs a yes to first.
    question: Option<VoiceNeed>,
    more: bool,
    voices_open: bool,
    songs_open: bool,
    inbox_open: bool,
    /// What is known of the files in the inbox that were in sight: a picture and a length.
    recent: Files,
    recent_asked: HashSet<PathBuf>,
    projects: projects::View,
    /// Where the box was drawn, which is where files go that are dropped.
    pub(super) area: Option<egui::Rect>,
}

/// What is under More.
struct Options {
    shape: Option<&'static str>,
    skill: Option<String>,
    pace: Option<Pace>,
    motion: Option<ExplainerMotion>,
    voice: Option<String>,
    music: Option<Bed>,
    clips: usize,
    find: bool,
    name: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            shape: None,
            skill: None,
            pace: None,
            motion: None,
            voice: None,
            music: None,
            clips: 3,
            find: false,
            name: String::new(),
        }
    }
}

/// What the words in the box are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Means {
    Nothing,
    /// What to make. The rest of it goes to the prompt box after the first cut.
    Wish,
    /// VeeCut says it.
    Script,
    /// The video shows it, a line for each scene.
    Lines,
    Lyrics,
}

/// Music for a video that got none.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Song<'a> {
    /// The person's own, from their music folder.
    Own(&'a Path),
    /// VeeCut makes it.
    Made(Bed),
}

impl Song<'_> {
    fn name(self) -> String {
        match self {
            Self::Own(file) => file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            Self::Made(bed) => bed.label().into(),
        }
    }
}

/// What a kind cannot do without.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    Recording,
    Song,
    Footage,
    Lines,
    Voice,
    Pictures,
}

impl Start {
    pub(super) fn new(ws: &Workspace) -> Self {
        let mut start = Self {
            files: Files::new(),
            words: String::new(),
            read: words::Read::default(),
            revision: 0,
            kind: None,
            guess: None,
            options: Options::default(),
            pictures: Pictures::default(),
            voices: None,
            inbox: Vec::new(),
            own_song: None,
            sample: None,
            ffmpeg: None,
            work: None,
            error: None,
            question: None,
            more: false,
            voices_open: false,
            songs_open: false,
            inbox_open: false,
            recent: Files::new(),
            recent_asked: HashSet::new(),
            projects: projects::View::default(),
            area: None,
        };
        start.refresh(ws);
        start
    }

    /// Looks again at what waits in the workspace.
    pub(super) fn refresh(&mut self, ws: &Workspace) {
        self.inbox = inbox_files(ws);
        // The last one is what somebody came for.
        self.inbox
            .sort_by_cached_key(|(path, _)| std::cmp::Reverse(mtime(path)));
        self.own_song = recipes::first_audio(&ws.root.join("my-sounds/music"));
    }

    /// Empties the box after its video was made.
    fn reset(&mut self) {
        self.files.clear();
        self.say(String::new());
        self.kind = None;
        self.guess = None;
        self.options = Options::default();
        self.pictures = Pictures::default();
    }

    pub(super) fn give(&mut self, paths: Vec<PathBuf>) {
        self.error = None;
        self.files.give(paths);
    }

    pub(super) fn say(&mut self, words: String) {
        self.words = words;
        self.said();
    }

    /// The words in the field changed.
    fn said(&mut self) {
        self.read = words::read(&self.words);
        self.revision += 1;
        self.error = None;
    }

    pub(super) fn choose(&mut self, kind: Option<VideoKind>) {
        self.kind = kind;
        self.error = None;
    }

    /// Why there is no first cut although nothing runs any more.
    pub(super) fn stopped_by(&self) -> Option<String> {
        let voice = self.question.as_ref().map(|need| match need {
            VoiceNeed::Download(need) => need.to_string(),
            VoiceNeed::Credits(need) => need.to_string(),
        });
        self.error.clone().or(voice)
    }

    /// Making a video, by itself or by hand.
    pub(super) fn working(&self) -> bool {
        self.work.is_some()
    }

    /// Something in the box is still being looked at.
    pub(super) fn looking(&self) -> bool {
        self.files.reading()
            || self.sample.is_some()
            || self
                .guess
                .as_ref()
                .is_some_and(|(_, job)| job.result.is_none())
            || self
                .voices
                .as_ref()
                .is_some_and(|(_, job)| job.result.is_none())
    }

    /// Everything it shows has arrived, for a screenshot.
    pub(super) fn settled(&self) -> bool {
        !self.looking() && !self.recent.reading()
    }

    /// Takes in what workers found out about the box, and asks for what is not known yet.
    /// Returns problems to tell.
    fn poll(&mut self, ctx: &egui::Context, ws: &Workspace) -> Vec<String> {
        self.recent.poll(ctx);
        let (words, problems) = self.files.poll(ctx);
        if let Some(words) = words {
            self.say(words::of_a_file(words));
        }
        if let Some((_, job)) = &mut self.guess {
            job.poll();
        }
        if self.kind.is_none() && self.read.kind.is_none() && !self.files.reading() {
            let usable = self.files.list.iter().filter(|file| file.seen().is_some());
            let files: Vec<_> = usable.map(|file| file.path.clone()).collect();
            if files.is_empty() {
                self.guess = None;
            } else if self.guess.as_ref().is_none_or(|(known, _)| *known != files) {
                let (ws, given) = (ws.clone(), files.clone());
                let job = Job::spawn(move |progress| {
                    let mut request = EditRequest::new(VideoKind::default());
                    recipes::choose(&ws, &given, None, &mut request, progress)?;
                    Ok(request.kind)
                });
                self.guess = Some((files, job));
            }
        }
        if let Some((_, job)) = &mut self.voices {
            job.poll();
        }
        let idle = self
            .voices
            .as_ref()
            .is_none_or(|(_, job)| job.result.is_some());
        let known = self.voices.as_ref().map(|(revision, _)| *revision);
        if idle && known != Some(self.revision) && self.means(self.kind_now()) == Means::Script {
            let words = self.words.clone();
            let job = Job::spawn(move |_| Ok(speak::voices_for(&words)));
            self.voices = Some((self.revision, job));
        }
        problems
    }

    /// The voice that reads the script: the one somebody chose, or else the first.
    fn voice(&self) -> Option<&Voice> {
        let voices = self.voices.as_ref()?.1.result.as_ref()?.as_ref().ok()?;
        let chosen = |voice: &&Voice| Some(&voice.id) == self.options.voice.as_ref();
        voices.iter().find(chosen).or(voices.first())
    }

    /// Says where the script goes, when a voice of a company reads it.
    fn script_goes_to(&self) -> Option<String> {
        let company = self.voice()?.engine.company()?;
        Some(format!("Your script goes to {company}."))
    }

    /// The music a vlog or a promo is cut to when nobody gave a song. None for other kinds.
    fn song(&self, kind: Option<VideoKind>) -> Option<Song<'_>> {
        let kind = kind.filter(|kind| matches!(kind, VideoKind::Vlog | VideoKind::Promo))?;
        if self.has(InboxKind::Audio) > 0 {
            return None;
        }
        Some(
            match (self.options.music.or(self.read.mood), &self.own_song) {
                (Some(bed), _) => Song::Made(bed),
                (None, Some(file)) => Song::Own(file),
                (None, None) => Song::Made(Bed::suits(kind)),
            },
        )
    }

    /// The kind this is going to be. `None` while nothing says it.
    fn kind_now(&self) -> Option<VideoKind> {
        if let Some(kind) = self.kind.or(self.read.kind) {
            return Some(kind);
        }
        let text = self.read.words > 0 && !self.read.wish;
        let song = self
            .files
            .list
            .iter()
            .any(|file| file.what == InboxKind::Audio);
        let from_words = || {
            if self.read.timed {
                VideoKind::MusicVideo
            } else if song && self.read.lines > 1 && self.read.short {
                VideoKind::Promo
            } else {
                VideoKind::Explainer
            }
        };
        if self.files.list.is_empty() {
            return text.then(from_words);
        }
        // Without anybody who talks, words that somebody pasted are what the video is about.
        match self.guess.as_ref()?.1.result.as_ref()? {
            Ok(VideoKind::Vlog) if text => Some(from_words()),
            Ok(kind) => Some(*kind),
            Err(_) => Some(VideoKind::default()),
        }
    }

    fn means(&self, kind: Option<VideoKind>) -> Means {
        if self.read.words == 0 {
            return Means::Nothing;
        }
        if self.read.wish && self.kind.is_none() {
            return Means::Wish;
        }
        match kind {
            Some(VideoKind::Explainer) => Means::Script,
            Some(VideoKind::Documentary) if !self.anyone_heard() => Means::Script,
            Some(VideoKind::Promo) => Means::Lines,
            Some(VideoKind::MusicVideo) => Means::Lyrics,
            _ => Means::Wish,
        }
    }

    /// A video with sound was given.
    fn anyone_heard(&self) -> bool {
        self.seen()
            .any(|(what, info)| what == InboxKind::Video && info.has_audio)
    }

    fn seen(&self) -> impl Iterator<Item = (InboxKind, &media::MediaInfo)> {
        let files = self.files.list.iter();
        files.filter_map(|file| Some((file.what, &file.seen()?.info)))
    }

    fn has(&self, what: InboxKind) -> usize {
        self.files
            .list
            .iter()
            .filter(|file| file.what == what)
            .count()
    }

    /// What is missing before a first cut of `kind` can start.
    fn needs(&self, kind: Option<VideoKind>) -> Vec<Need> {
        let videos = self.has(InboxKind::Video);
        let (pictures, sounds) = (self.has(InboxKind::Image), self.has(InboxKind::Audio));
        let means = self.means(kind);
        let mut needs = Vec::new();
        let mut need = |missing: bool, what| {
            if missing {
                needs.push(what);
            }
        };
        let Some(kind) = kind else {
            // A wish that names no kind is about a recording.
            need(
                means == Means::Wish && self.files.list.is_empty(),
                Need::Recording,
            );
            return needs;
        };
        let made = self.pictures.accepted().is_some();
        match kind {
            VideoKind::Vlog => need(videos + pictures == 0, Need::Footage),
            VideoKind::MusicVideo => {
                need(sounds == 0 && self.own_song.is_none(), Need::Song);
                need(videos + pictures == 0 && !made, Need::Footage);
            }
            VideoKind::Promo => need(means != Means::Lines, Need::Lines),
            VideoKind::Explainer => {
                let voice = means == Means::Script || sounds > 0 || self.anyone_heard();
                need(!voice, Need::Voice);
            }
            VideoKind::Documentary => {
                let script = means == Means::Script;
                need(videos == 0 && !script, Need::Recording);
                let shown = videos + pictures - usize::from(!script && videos > 0);
                need(shown == 0 && !self.options.find && !made, Need::Pictures);
            }
            _ => need(videos == 0, Need::Recording),
        }
        needs
    }

    /// Whether the first cut listens to what is said in the files.
    fn listens(&self, kind: VideoKind) -> bool {
        !matches!(kind, VideoKind::Vlog | VideoKind::Promo)
            && self.means(Some(kind)) != Means::Script
            && !self.sample_given()
    }

    /// The sample brings its own words.
    fn sample_given(&self) -> bool {
        self.files
            .list
            .iter()
            .any(|file| file.seen().is_some_and(|seen| seen.sample))
    }
}

/// Kinds that are cut by what is said, so somebody has to be heard in them.
fn cut_by_speech(kind: VideoKind) -> bool {
    !matches!(
        kind,
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
    )
}

impl Studio {
    pub(super) fn welcome(&mut self, ui: &mut egui::Ui) {
        const WIDEST: f32 = 1200.0;
        let margin = egui::Margin::symmetric(theme::PANEL_MARGIN * 2, 0);
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let room = ui.available_width() - margin.sum().x;
                        let width = room.min(WIDEST);
                        let side = (ui.available_width() - width) / 2.0;
                        // More air around the title in a tall window.
                        let air = (ui.ctx().content_rect().height() * 0.04).clamp(8.0, 40.0);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(side);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                                ui.add_space(air);
                                ui.vertical_centered(|ui| {
                                    let title = egui::RichText::new("What are you making?");
                                    ui.label(title.text_style(theme::display()));
                                });
                                ui.add_space(air * 0.4);
                                self.give_ui(ui);
                                ui.add_space(air * 0.7);
                                self.kinds_ui(ui);
                                ui.add_space(air * 0.8);
                                self.projects_ui(ui);
                                ui.add_space(24.0);
                            });
                        });
                    });
            });
        self.start_dialogs(ui.ctx());
    }

    /// The ten kinds. One click chooses, and the box asks for what is missing.
    fn kinds_ui(&mut self, ui: &mut egui::Ui) {
        // They are the page until there are projects.
        let first = self.projects.is_empty();
        let columns = if ui.available_width() >= 1168.0 && !first {
            10
        } else {
            5
        };
        let gap = egui::vec2(12.0, 10.0);
        let width = (ui.available_width() - gap.x * (columns as f32 - 1.0)) / columns as f32;
        let tall = ui.ctx().content_rect().height() >= 760.0;
        let shape = match columns {
            10 => 1.3,
            _ if first && tall => 1.7,
            _ => 2.2,
        };
        let height = (width / shape).round() + kit::LABELS;
        let now = self.start.kind_now();
        let mut chosen = None;
        let resting = self.start.working();
        let area = ui.scope(|ui| {
            // Under one veil: each drawing is many shapes, which would shine through each other.
            ui.visuals_mut().disabled_alpha = 1.0;
            if resting {
                ui.disable();
            }
            kit::cells(
                ui,
                kinds::ORDER.len(),
                columns,
                height,
                gap,
                None,
                |ui, index| {
                    let kind = kinds::ORDER[index];
                    let about = kinds::about(kind);
                    let card = kit::Card::new(about.name).under(about.needs);
                    let card = card.selected(now == Some(kind)).without_plus();
                    let picked = card.show(ui, |ui, rect| kinds::paint(ui, rect, kind));
                    if picked.card.clicked() {
                        // A second click leaves it to VeeCut again.
                        chosen = Some((self.start.kind != Some(kind)).then_some(kind));
                    }
                },
            );
        });
        if resting {
            let veil = theme::BG_APP.gamma_multiply(0.65);
            ui.painter().rect_filled(area.response.rect, 0, veil);
        }
        if let Some(kind) = chosen {
            self.start.choose(kind);
        }
    }

    /// Collects the start screen's background work.
    pub(super) fn poll_welcome(&mut self, ctx: &egui::Context) {
        self.readiness.poll();
        for problem in self.start.poll(ctx, &self.workspace) {
            self.notice(problem);
        }
        if let Some(result) = self.start.sample.as_mut().and_then(Job::finished) {
            self.start.sample = None;
            match result {
                Ok(path) => self.start.give(vec![path]),
                Err(error) => self.notice(format!("Could not make the sample: {error}")),
            }
        }
        if let Some(result) = self.start.ffmpeg.as_mut().and_then(Job::finished) {
            let stopped = self.start.ffmpeg.take().is_some_and(|job| job.cancelling());
            match result {
                Ok(()) => {
                    self.readiness = Job::spawn(|_| Ok(Readiness::check()));
                    self.start.files.look_again();
                }
                Err(_) if stopped => {}
                Err(error) => self.notice(format!("Could not get ffmpeg: {error}")),
            }
        }
        self.poll_work();
    }
}

/// Such as "5 min ago" or "yesterday".
pub(crate) fn ago(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    match (minutes, hours, days) {
        (0, _, _) => "just now".into(),
        (_, 0, _) => format!("{minutes} min ago"),
        (_, _, 0) => format!("{hours} h ago"),
        (_, _, 1) => "yesterday".into(),
        (_, _, 2..=13) => format!("{days} days ago"),
        _ => format!("{} weeks ago", days / 7),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Stage;
    use veecut_engine::speak::{Engine, State};

    #[test]
    fn a_voice_that_costs_money_says_so_and_where_the_script_goes() {
        let voice = |name: &str, engine: Engine, state| Voice {
            id: name.to_lowercase(),
            name: name.into(),
            about: "Woman",
            engine,
            languages: vec!["English"],
            state,
            credit: None,
        };
        let voices = vec![
            voice("Harper", Engine::Phonon, State::Ready),
            voice("Kore", Engine::Gemini, State::Ready),
            voice("Sarah", Engine::ElevenLabs, State::Ready),
        ];
        let about = |voice: &Voice| give::about_voice(voice).unwrap();
        assert_eq!(about(&voices[0]), "Woman");
        assert_eq!(about(&voices[1]), "Gemini, may cost. Woman");
        assert_eq!(about(&voices[2]), "ElevenLabs, may cost. Woman");

        let mut start = given(&[], VideoKind::Explainer);
        let sent = |start: &mut Start, voices: &[Voice], chosen: Option<&str>| {
            let voices = voices.to_vec();
            let mut job = Job::spawn(move |_| Ok(voices));
            while job.result.is_none() {
                job.poll();
            }
            start.voices = Some((0, job));
            start.options.voice = chosen.map(str::to_owned);
            start.script_goes_to()
        };
        assert_eq!(sent(&mut start, &voices, None), None);
        let to = |company: &str| Some(format!("Your script goes to {company}."));
        assert_eq!(sent(&mut start, &voices, Some("kore")), to("Google"));
        // The person saved one as the voice for every script.
        assert_eq!(sent(&mut start, &voices[2..], None), to("ElevenLabs"));
    }

    /// A box with files that were looked at: "talk.mp4" has sound, "walk.mp4" has none.
    fn given(names: &[&str], guess: VideoKind) -> Start {
        let temp = tempfile::tempdir().unwrap();
        let mut start = Start::new(&Workspace {
            root: temp.path().into(),
        });
        let mut paths = Vec::new();
        for name in names {
            let path = PathBuf::from(name);
            let what = inbox_kind(&path).unwrap();
            let video = what == InboxKind::Video;
            let info = media::MediaInfo {
                kind: match what {
                    InboxKind::Video => AssetKind::Video,
                    InboxKind::Audio => AssetKind::Audio,
                    InboxKind::Image => AssetKind::Image,
                },
                duration: 12.0,
                width: 1080,
                height: 1920,
                fps: 30.0,
                has_video: video,
                has_audio: what == InboxKind::Audio || video && name.starts_with("talk"),
                audio_channels: 1,
                audio_rate: 48_000,
                audio_tracks: 1,
            };
            let mut file = files::File::new(path.clone(), what);
            file.seen = Some(Ok(files::Seen {
                info,
                sample: false,
            }));
            start.files.list.push(file);
            paths.push(path);
        }
        if !paths.is_empty() {
            let mut job = Job::spawn(move |_| Ok(guess));
            while job.result.is_none() {
                job.poll();
            }
            start.guess = Some((paths, job));
        }
        start
    }

    const SCRIPT: &str = "Alam mo ba na ang unang kape ng Pilipinas ay galing sa Lipa, Batangas? \
        Noong 1886, tayo ang pinakamalaking supplier ng kape sa buong mundo.";

    #[test]
    fn what_is_in_the_box_says_the_kind_and_what_is_still_missing() {
        use VideoKind::*;
        let cases: [(&[&str], &str, VideoKind, &[Need]); 11] = [
            (&["talk.mp4"], "", TalkingHeadShort, &[]),
            (&["walk.mp4", "song.mp3"], "", Vlog, &[]),
            (&["walk.mp4"], "", Vlog, &[]),
            (&[], SCRIPT, Explainer, &[]),
            // Pictures for a script, and lines for a song.
            (&["walk.mp4", "cat.jpg"], SCRIPT, Explainer, &[]),
            (
                &["walk.mp4", "song.mp3"],
                "Ang lamig.\nAng sarap.",
                Promo,
                &[],
            ),
            (
                &["song.mp3"],
                "[00:01.0] La la la",
                MusicVideo,
                &[Need::Footage],
            ),
            (&[], "make a promo", Promo, &[Need::Lines]),
            (&[], "gawin mong vlog", Vlog, &[Need::Footage]),
            (
                &["walk.mp4"],
                "make a music video",
                MusicVideo,
                &[Need::Song],
            ),
            (
                &["talk.mp4"],
                "make a documentary",
                Documentary,
                &[Need::Pictures],
            ),
        ];
        for (files, words, kind, needs) in cases {
            let guess = if files.contains(&"talk.mp4") {
                TalkingHeadShort
            } else {
                Vlog
            };
            let mut start = given(files, guess);
            start.say(words.into());
            let now = start.kind_now();
            assert_eq!(now, Some(kind), "{files:?} {words:?}");
            assert_eq!(start.needs(now), needs, "{files:?} {words:?}");
        }

        let mut empty = given(&[], Vlog);
        assert_eq!((empty.kind_now(), empty.needs(None)), (None, vec![]));
        empty.say("make it funny and fast".into());
        assert_eq!(empty.kind_now(), None);
        assert_eq!(empty.needs(None), [Need::Recording]);
        // What somebody chose stays, whatever is in the box.
        let mut start = given(&["talk.mp4"], TalkingHeadShort);
        start.choose(Some(Podcast));
        start.say(SCRIPT.into());
        assert_eq!(start.kind_now(), Some(Podcast));
        assert_eq!(start.means(Some(Podcast)), Means::Wish);
    }

    /// The whole screen on a workspace with one project, without a window.
    struct Screen {
        studio: Studio,
        stage: Stage,
        _dir: tempfile::TempDir,
    }

    impl Screen {
        fn open() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let ws = Workspace::init(dir.path()).unwrap();
            let canvas = Canvas::vertical();
            ws.create_project("Earlier", VideoKind::Vlog, canvas)
                .unwrap();
            let studio = Studio::new(StudioOptions {
                workspace: dir.path().into(),
                project: None,
            })
            .unwrap();
            let mut screen = Self {
                studio,
                stage: Stage::new([1440.0, 900.0]),
                _dir: dir,
            };
            screen.settle();
            screen
        }

        fn draw(&mut self, events: Vec<egui::Event>) {
            let studio = &mut self.studio;
            self.stage.frame(events, |ui| {
                studio.poll_browser(ui.ctx());
                studio.poll_welcome(ui.ctx());
                studio.welcome(ui);
            });
        }

        /// Draws until nothing in the box is being looked at.
        fn settle(&mut self) {
            let began = Instant::now();
            for quiet in 0.. {
                self.draw(vec![]);
                let start = &self.studio.start;
                let busy = start.looking() || self.studio.readiness.result.is_none();
                if quiet >= 4 && !busy {
                    break;
                }
                assert!(began.elapsed() < Duration::from_secs(60));
                thread::sleep(Duration::from_millis(5));
            }
        }

        fn click(&mut self, name: &str) {
            let at = self.stage.part(name).rect.center();
            for event in crate::testing::click_at(at) {
                self.draw(vec![event]);
            }
            self.settle();
        }

        fn sees(&self, name: &str) -> bool {
            crate::testing::find(&self.stage.parts, name).is_some()
        }

        fn names(&self) -> Vec<&str> {
            let cards = self.studio.projects.iter();
            cards.map(|card| card.name()).collect()
        }
    }

    const MAKE: &str = "Make a first cut";

    #[cfg(target_os = "macos")]
    #[test]
    fn without_ffmpeg_one_button_gets_it_and_what_needs_it_waits() {
        let test = "without_ffmpeg_one_button_gets_it_and_what_needs_it_waits";
        if !crate::services::isolated(module_path!(), test) {
            return;
        }
        let mut screen = Screen::open();
        let found = || Ok(PathBuf::from("/opt/homebrew/bin/ffprobe"));
        let missing = Err(anyhow::anyhow!("ffmpeg is not installed. Install it."));
        let ready = Readiness::new(missing, found(), &[], "auto");
        screen.studio.readiness.result = Some(Ok(ready));
        screen.settle();
        let size = veecut_engine::ffmpeg::download_size().unwrap();
        assert!(screen.sees(&format!("Get it, {} MB", size.div_ceil(1_000_000))));
        assert!(!screen.stage.part("Try the sample").enabled);
        assert!(!screen.stage.part(MAKE).enabled);
    }

    #[cfg(unix)]
    #[test]
    fn a_kind_asks_for_what_it_misses_and_the_button_waits_for_it() {
        let test = "a_kind_asks_for_what_it_misses_and_the_button_waits_for_it";
        if !crate::services::isolated(module_path!(), test) || media::ffmpeg().is_err() {
            return;
        }
        let mut screen = Screen::open();
        assert!(!screen.stage.part(MAKE).enabled);
        assert!(screen.sees("Try the sample") && screen.sees("Start empty"));
        screen.click("Music video");
        assert!(screen.sees("Add a song") && screen.sees("Add clips"));
        // VeeCut has music of its own for a vlog, chosen from the start and changed with a press.
        screen.click("Vlog");
        assert!(!screen.sees("Add a song") && screen.sees("Add clips"));
        assert!(!screen.stage.part(MAKE).enabled);
        screen.click("Music: Upbeat");
        let began = Instant::now();
        while !screen.sees("Night forest") {
            assert!(began.elapsed() < Duration::from_secs(60), "no music");
            screen.settle();
        }
        screen.click("Arcade");
        screen.click("Music: Arcade");
        let request = |screen: &Screen| screen.studio.start.request(VideoKind::Vlog, None).0;
        assert_eq!(request(&screen).bed, Some(Bed::Arcade));

        let trip = screen.studio.workspace.root.join("trip");
        std::fs::create_dir(&trip).unwrap();
        let run = |args: &str, name: &str| {
            let mut cmd = media::ffmpeg_command().unwrap();
            cmd.arg("-y").args(args.split_whitespace());
            media::run(cmd.arg(trip.join(name))).unwrap();
        };
        // Noise, like water filmed: a test pattern would pass for a screen recording.
        let sea = "nullsrc=s=64x36:r=10:d=2,geq=random(1)*255:128:128";
        run(&format!("-f lavfi -i {sea} -c:v mpeg4"), "sea.mp4");
        run("-f lavfi -i sine=d=4", "song.wav");
        screen.studio.start.give(vec![trip.clone()]);
        screen.settle();
        assert!(!screen.sees("Add clips") && !screen.sees("Music: Arcade"));
        assert_eq!(
            request(&screen).bed,
            None,
            "the song that was given is the song"
        );
        assert!(screen.stage.part(MAKE).enabled);
        assert!(screen.sees("Edit by hand") && !screen.sees("Try the sample"));
        assert_eq!(screen.studio.start.files.name.as_deref(), Some("trip"));

        // A second click on the kind leaves it to VeeCut, which sees the same in these files.
        screen.click("Vlog");
        assert_eq!(screen.studio.start.kind, None);
        assert_eq!(screen.studio.start.kind_now(), Some(VideoKind::Vlog));

        // A file nobody can open is named with a way out, and nothing starts before.
        let broken = trip.join("broken.mp4");
        std::fs::write(&broken, "no video").unwrap();
        screen.studio.start.give(vec![broken]);
        screen.settle();
        assert!(screen.sees("broken.mp4 cannot be opened."));
        assert!(!screen.stage.part(MAKE).enabled);
        screen.click("Remove");
        assert!(screen.stage.part(MAKE).enabled);

        screen.click("Edit by hand");
        let began = Instant::now();
        while screen.studio.document.is_none() {
            assert!(began.elapsed() < Duration::from_secs(30));
            screen.draw(vec![]);
        }
        let project = &screen.studio.document.as_ref().unwrap().project;
        // The song is longer than the clip and ends with it.
        assert_eq!((project.name.as_str(), project.duration()), ("trip", 2.0));
        assert!(
            screen.studio.start.files.list.is_empty(),
            "the box is empty again"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_voice_of_a_script_is_seen_and_changed_beside_its_pictures() {
        let test = "the_voice_of_a_script_is_seen_and_changed_beside_its_pictures";
        if !crate::services::isolated(module_path!(), test) {
            return;
        }
        let mut screen = Screen::open();
        screen.studio.start.say(
            "Did you know that coffee was once banned in Mecca? In 1511 the governor thought it \
             made people think too much, so he closed every coffee house in the city."
                .into(),
        );
        let began = Instant::now();
        while screen.studio.start.voice().is_none() {
            assert!(began.elapsed() < Duration::from_secs(30), "no voices");
            screen.settle();
        }
        screen.settle();
        let first = screen.studio.start.voice().unwrap().name.clone();
        screen.click(&format!("Voice: {first}"));
        let voices = screen.studio.start.voices.as_ref().unwrap();
        let voices = voices.1.result.as_ref().unwrap().as_ref().unwrap();
        let other = voices.iter().find(|voice| voice.name != first).unwrap();
        let (id, name) = (other.id.clone(), other.name.clone());
        screen.click(&name);
        assert_eq!(screen.studio.start.options.voice, Some(id));
        assert!(screen.sees(&format!("Voice: {name}")));
    }

    #[cfg(unix)]
    #[test]
    fn a_script_for_a_paid_voice_asks_with_the_price_before_anyone_reads_it() {
        const HIGGSFIELD: &str = r#"#!/bin/sh
echo "$1 $2" >> "$HOME/asked"
case "$1 $2" in
"voices list") echo '{"items":[{"id":"v-1","name":"Grady","voice_type":"preset"}]}' ;;
"model get") echo '{"display_name":"Speech","type":"audio","params":[{"name":"prompt","type":"string"},{"name":"variant","type":"string"},{"name":"voice_id","type":"string"},{"name":"voice_type","type":"string"}]}' ;;
"generate cost") echo '{"credits":1.05}' ;;
*) echo 'Error: not now' >&2; exit 1 ;;
esac
"#;
        let test = "a_script_for_a_paid_voice_asks_with_the_price_before_anyone_reads_it";
        if !crate::services::isolated(module_path!(), test) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        std::fs::write(home.join("programs/higgsfield"), HIGGSFIELD).unwrap();
        let config = "[skills]\nauto_sync_hours = 0\n[higgsfield]\nconnected = true\n";
        std::fs::write(home.join("config.toml"), config).unwrap();
        let mut screen = Screen::open();
        let start = &mut screen.studio.start;
        start.say("Did you know that coffee was once banned in Mecca? It was too much.".into());
        start.options.voice = Some("higgsfield/grady".into());
        screen.settle();
        screen.studio.make_first_cut(None);
        let began = Instant::now();
        while screen.studio.start.question.is_none() {
            let error = &screen.studio.start.error;
            assert!(error.is_none(), "{error:?}");
            assert!(began.elapsed() < Duration::from_secs(30), "no price");
            screen.settle();
        }
        screen.settle();
        assert!(screen.sees("Have Grady read it?") && screen.sees("Read it, 1.05 credits"));
        screen.click("Not now");
        assert!(screen.studio.start.question.is_none() && !screen.studio.start.working());
        let asked = std::fs::read_to_string(home.join("asked")).unwrap();
        assert!(!asked.contains("generate create"), "{asked}");
    }

    #[cfg(unix)]
    #[test]
    fn a_recent_recording_goes_in_the_box_with_one_press() {
        let test = "a_recent_recording_goes_in_the_box_with_one_press";
        if !crate::services::isolated(module_path!(), test) {
            return;
        }
        let mut screen = Screen::open();
        assert!(!screen.sees("Recent recordings"));
        let inbox = screen.studio.workspace.inbox();
        let hour = Duration::from_secs(3600);
        for (name, ago) in [("a.mp4", 3), ("b.mp4", 1), ("c.mp4", 2)] {
            let file = std::fs::File::create(inbox.join(name)).unwrap();
            file.set_modified(SystemTime::now() - hour * ago).unwrap();
        }
        let ws = screen.studio.workspace.clone();
        screen.studio.start.refresh(&ws);
        screen.settle();
        screen.click("Recent recordings");
        let top = |name: &str| screen.stage.part(name).rect.top();
        assert!(top("b.mp4") < top("c.mp4") && top("c.mp4") < top("a.mp4"));
        screen.click("b.mp4");
        let given = &screen.studio.start.files.list;
        assert_eq!(given.len(), 1);
        assert!(given[0].path.ends_with("b.mp4"));
    }

    #[cfg(unix)]
    #[test]
    fn a_project_is_renamed_copied_and_only_deleted_after_a_yes() {
        let test = "a_project_is_renamed_copied_and_only_deleted_after_a_yes";
        if !crate::services::isolated(module_path!(), test) {
            return;
        }
        let mut screen = Screen::open();
        screen.click("More for Earlier");
        screen.click("Rename");
        let all = crate::testing::key(egui::Key::A, egui::Modifiers::COMMAND);
        screen.draw(vec![all]);
        screen.draw(vec![egui::Event::Text("Later".into())]);
        screen.draw(vec![crate::testing::key(
            egui::Key::Enter,
            egui::Modifiers::NONE,
        )]);
        screen.settle();
        assert_eq!(screen.names(), ["Later"]);

        screen.click("More for Later");
        screen.click("Duplicate");
        assert_eq!(screen.names().len(), 2);

        screen.click("More for Later");
        screen.click("Delete");
        assert!(screen.sees("Keep it"));
        screen.click("Keep it");
        assert!(!screen.sees("Keep it"));
        assert_eq!(screen.studio.workspace.list_projects().unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn the_clips_of_one_recording_stand_in_their_order() {
        let test = "the_clips_of_one_recording_stand_in_their_order";
        if !crate::services::isolated(module_path!(), test) {
            return;
        }
        let mut screen = Screen::open();
        let make = |n| {
            let ws = &screen.studio.workspace;
            let name = format!("Talk clip {n}");
            let made = ws.create_project(&name, VideoKind::Clips, Canvas::vertical());
            made.unwrap().0
        };
        // As they were finished.
        let mut report = EditReport::default();
        report.projects.extend([2, 10, 1].map(make));
        screen.studio.show_first_cut(report);
        let names = ["Talk clip 1", "Talk clip 2", "Talk clip 10", "Earlier"];
        assert_eq!(screen.names(), names);
    }

    #[test]
    fn only_what_this_computer_lacks_is_named_with_the_engines_fix() {
        let found = || Ok(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        let groq = "groq: GROQ_API_KEY is not set".to_string();
        let local = |state: &str| format!("local: {state} (used by default)");
        let installed = local("ready (large-v3-turbo at /models/ggml.bin)");
        let both = |local: &str| [groq.clone(), local.to_owned()];

        let ready = Readiness::new(found(), found(), &both(&installed), "auto");
        assert!(ready.tools.is_empty());
        assert_eq!((ready.speech, ready.download), (None, None));

        let fix = "ffmpeg is not installed. Install it.";
        let missing = Err(anyhow::anyhow!(fix));
        let ready = Readiness::new(missing, found(), &both(&installed), "auto");
        assert_eq!(ready.tools, [fix]);

        let whisperless = local("this VeeCut was built without whisper.cpp; use Groq instead");
        let ready = Readiness::new(found(), found(), &both(&whisperless), "auto");
        assert!(ready.speech.is_some());

        // A model still to download is nothing missing, but it is said before starting.
        let pending =
            local("ready; the large-v3-turbo model (about 574 MB) downloads to /m on first use");
        let ready = Readiness::new(found(), found(), &both(&pending), "auto");
        assert_eq!(ready.speech, None);
        assert!(ready.download.unwrap().contains("(about 574 MB)"));

        // A provider named in config.toml is the one that has to work.
        let ready = Readiness::new(found(), found(), &both(&installed), "groq");
        assert!(ready.speech.is_some());
    }

    #[test]
    fn how_far_comes_from_the_latest_line() {
        assert_eq!(line_fraction("Model download 40%"), Some(0.4));
        assert_eq!(line_fraction("Transcribing: 100%"), Some(1.0));
        assert_eq!(line_fraction("video 0%"), Some(0.0));
        assert_eq!(line_fraction("Speaking 3 of 5"), Some(0.4));
        assert_eq!(line_fraction("Clip 1 of 3: The hook"), None);
        assert_eq!(line_fraction("Transcribing clip.mp4"), None);
        assert_eq!(line_fraction("Model download 140%"), None);
    }
}
