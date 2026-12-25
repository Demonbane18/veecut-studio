use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use rodio::{Player, Source};
use veecut_engine::{
    project::{Canvas, Project},
    render,
};

/// Pick an integer multiple of the canvas's reduced ratio, not two rounded sides.
pub(super) fn preview_size(canvas: &Canvas, long_edge: u32) -> [u32; 2] {
    let (mut a, mut b) = (canvas.width, canvas.height);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let width = canvas.width / a;
    let height = canvas.height / a;
    let scale = (long_edge / width.max(height)).max(1);
    [width * scale, height * scale]
}

pub(super) fn matches_canvas(canvas: &Canvas, [width, height]: [usize; 2]) -> bool {
    width as u64 * u64::from(canvas.height) == height as u64 * u64::from(canvas.width)
}

struct Wav {
    samples: hound::WavIntoSamples<BufReader<File>, i16>,
    /// Samples left to play, always whole stereo frames.
    left: u64,
    duration: Duration,
}

/// The frame at `seconds`. Rounding the same timeline time always gives the same frame, so
/// stretches cut at one time meet without a gap or an overlap.
fn frame(seconds: f64) -> u32 {
    (seconds.max(0.0) * 48_000.0).round() as u32
}

impl Wav {
    /// From `from` to `until` seconds into the file, in whole frames. rodio's `take_duration`
    /// counts in truncated nanoseconds and can stop mid-frame, which would swap the channels of
    /// everything queued after it.
    fn open(path: &Path, from: f64, until: f64) -> Result<Self> {
        let mut reader = hound::WavReader::open(path).context("opening the preview audio cache")?;
        let spec = reader.spec();
        ensure!(
            spec.channels == 2 && spec.sample_rate == 48_000 && spec.bits_per_sample == 16,
            "preview audio must be 48 kHz stereo 16-bit WAV"
        );
        let total = reader.duration();
        let start = frame(from).min(total);
        let stop = frame(until).clamp(start, total);
        reader.seek(start)?;
        Ok(Self {
            samples: reader.into_samples(),
            left: u64::from(stop - start) * 2,
            duration: Duration::from_secs_f64(f64::from(stop - start) / 48_000.0),
        })
    }
}

impl Iterator for Wav {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        self.samples
            .next()
            .and_then(Result::ok)
            .map(|sample| f32::from(sample) / 32768.0)
    }
}

/// Two equally long stretches, the first fading out as the second fades in, frame by frame.
struct Blend {
    out: Wav,
    into: Wav,
    frames: u64,
    sample: u64,
}

impl Iterator for Blend {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let (a, b) = (self.out.next()?, self.into.next()?);
        let w = ((self.sample / 2) as f32 + 0.5) / self.frames.max(1) as f32;
        self.sample += 1;
        Some(a * (1.0 - w) + b * w)
    }
}

impl Source for Blend {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        2.try_into().expect("stereo is nonzero")
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        48_000.try_into().expect("sample rate is nonzero")
    }
    fn total_duration(&self) -> Option<Duration> {
        self.out.total_duration()
    }
}

impl Source for Wav {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        2.try_into().expect("stereo is nonzero")
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        48_000.try_into().expect("sample rate is nonzero")
    }
    fn total_duration(&self) -> Option<Duration> {
        Some(self.duration)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    /// `draft` pictures may be early by up to a keyframe gap (see `render_draft_frame`).
    Still {
        draft: bool,
    },
    Play,
    Audition {
        until: f64,
    },
}

struct Request {
    generation: u64,
    project: Project,
    dir: PathBuf,
    at: f64,
    size: [u32; 2],
    mode: Mode,
    context: egui::Context,
    started: Instant,
}

pub(crate) struct Frame {
    pub generation: u64,
    pub pixels: tiny_skia::Pixmap,
    /// Where each item is on a still. None while playing.
    pub boxes: Option<render::ItemBoxes>,
}

pub(crate) enum Event {
    Ready(u64, Arc<Player>, f64),
    End(u64, f64),
    Error(u64, String),
}

pub(crate) struct Playback {
    tx: mpsc::SyncSender<()>,
    pending: Arc<Mutex<Option<Request>>>,
    pub events: mpsc::Receiver<Event>,
    pub frame: Arc<Mutex<Option<Frame>>>,
    generation: Arc<AtomicU64>,
    /// The generation of the last request, until something stops it, and the last one the worker
    /// finished with.
    asked: Option<u64>,
    finished: Arc<AtomicU64>,
    /// The exact still at the start of this drag was too slow to follow a pointer.
    slow: Arc<AtomicBool>,
    /// The last still was a draft, so the exact one is still owed.
    drafted: bool,
    audio: Arc<Mutex<PreviewAudio>>,
    pub player: Option<Arc<Player>>,
    pub from: f64,
    pub playing: bool,
    /// Playing the edit itself, not a line of it.
    pub whole: bool,
    /// Where the playhead goes once this part has played to its end. Whoever stops it stays there.
    pub back: Option<f64>,
}

impl Playback {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let pending: Arc<Mutex<Option<Request>>> = Arc::new(Mutex::new(None));
        let worker_pending = Arc::clone(&pending);
        let (events_tx, events) = mpsc::channel();
        let frame = Arc::new(Mutex::new(None));
        let worker_frame = Arc::clone(&frame);
        let generation = Arc::new(AtomicU64::new(0));
        let worker_generation = Arc::clone(&generation);
        let finished = Arc::new(AtomicU64::new(0));
        let worker_finished = Arc::clone(&finished);
        let slow = Arc::new(AtomicBool::new(false));
        let worker_slow = Arc::clone(&slow);
        let audio = Arc::new(Mutex::new(PreviewAudio::default()));
        let worker_audio = Arc::clone(&audio);
        thread::spawn(move || {
            while rx.recv().is_ok() {
                let Some(request) = worker_pending
                    .lock()
                    .ok()
                    .and_then(|mut pending| pending.take())
                else {
                    continue;
                };
                if worker_generation.load(Ordering::Relaxed) != request.generation {
                    continue;
                }
                let began = Instant::now();
                let result = render_request(
                    &request,
                    &worker_generation,
                    &worker_frame,
                    &events_tx,
                    &worker_audio,
                );
                if let Ok(mut audio) = worker_audio.lock() {
                    audio.stop();
                }
                // Once End is visible the editor may exit immediately. Close the
                // device and release the temporary audio before posting it.
                match result {
                    Ok(Some(end)) => {
                        let _ = events_tx.send(Event::End(request.generation, end));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let _ =
                            events_tx.send(Event::Error(request.generation, format!("{error:#}")));
                    }
                }
                if matches!(request.mode, Mode::Still { draft: false }) {
                    worker_slow.store(began.elapsed() > SLOW_STILL, Ordering::Relaxed);
                }
                worker_finished.store(request.generation, Ordering::Release);
                request.context.request_repaint();
            }
        });
        Self {
            tx,
            pending,
            events,
            frame,
            generation,
            asked: None,
            back: None,
            finished,
            slow,
            drafted: false,
            audio,
            player: None,
            from: 0.0,
            playing: false,
            whole: false,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.asked = None;
        self.back = None;
        if let Some(player) = self.player.take() {
            player.stop();
        }
        if let Ok(mut audio) = self.audio.lock() {
            audio.stop();
        }
        self.playing = false;
    }

    pub fn request(
        &mut self,
        project: &Project,
        dir: &Path,
        at: f64,
        size: [u32; 2],
        mode: Mode,
        context: &egui::Context,
    ) {
        self.stop();
        self.asked = Some(self.generation());
        self.playing = !matches!(mode, Mode::Still { .. });
        self.whole = matches!(mode, Mode::Play);
        self.drafted = matches!(mode, Mode::Still { draft: true });
        let request = Request {
            generation: self.generation(),
            project: project.clone(),
            dir: dir.to_owned(),
            at,
            size,
            mode,
            context: context.clone(),
            started: Instant::now(),
        };
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(request);
        }
        let _ = self.tx.try_send(());
    }

    /// Whether to request a still now, and which kind. One is drawn at a time once it is `due`,
    /// and the next waits with whatever time the playhead has by then, so a scrub shows every
    /// picture the decoder can keep up with instead of cancelling each one for the next. Sources
    /// too slow for that show drafts while `dragging` and the exact frame where it stops.
    pub fn still_due(
        &mut self,
        due: &mut Option<Instant>,
        dragging: bool,
        context: &egui::Context,
    ) -> Option<Mode> {
        if !dragging {
            self.slow.store(false, Ordering::Relaxed);
            if std::mem::take(&mut self.drafted) {
                due.get_or_insert_with(Instant::now);
            }
        }
        let wait = (*due)?.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            context.request_repaint_after(wait);
            return None;
        }
        if self.drawing() {
            return None;
        }
        *due = None;
        Some(Mode::Still {
            draft: dragging && self.slow.load(Ordering::Relaxed),
        })
    }

    /// The last request is still being worked on, or its picture has not been taken yet. The
    /// worker asks for a repaint when that ends.
    fn drawing(&self) -> bool {
        self.asked
            .is_some_and(|asked| asked != self.finished.load(Ordering::Acquire))
            || self.frame.lock().is_ok_and(|frame| frame.is_some())
    }

    pub fn position(&self) -> Option<f64> {
        self.player
            .as_ref()
            .map(|player| self.from + player.get_pos().as_secs_f64())
    }

    /// A mix is running and no sound plays yet.
    pub fn preparing_audio(&self) -> bool {
        self.audio
            .try_lock()
            .map(|audio| audio.mix.is_some() && audio.player.is_none())
            .unwrap_or(true)
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An exact still that takes longer than this cannot follow a dragged playhead.
const SLOW_STILL: Duration = Duration::from_millis(120);

pub(crate) fn paused_frame_time(project: &Project, at: f64) -> f64 {
    let fps = project.canvas.fps;
    let last = ((project.duration() * fps - 1e-7).ceil() - 1.0).max(0.0);
    (at * fps).round().clamp(0.0, last) / fps
}

#[derive(Default)]
struct PreviewAudio {
    mix: Option<AudioMix>,
    bridge: Option<Bridge>,
    player: Option<Arc<Player>>,
}

impl PreviewAudio {
    fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
        // Kill and unlink, but never wait for ffmpeg on the UI thread.
        self.mix.take();
        self.bridge.take();
    }
}

/// Seconds of sound one bridge covers, how far ahead the next one starts, and how much
/// earlier it is mixed so its filters (limiter, ducking, cleanup) have settled where it plays.
const BRIDGE: f64 = 15.0;
const BRIDGE_AHEAD: f64 = 8.0;
const BRIDGE_WARMUP: f64 = 2.0;
/// Seconds over which one stretch of sound crossfades into the next. Separately mixed audio
/// matches the whole mix where they meet in every test, but a filter that does not repeat
/// exactly from run to run would click at a hard cut.
const HANDOVER: f64 = 0.02;

/// A WAV of preview sound and the timeline time its first sample plays at.
#[derive(Clone)]
struct Stretch {
    path: PathBuf,
    origin: f64,
}

impl Stretch {
    /// From `from` to `until` on the timeline.
    fn open(&self, from: f64, until: f64) -> Result<Wav> {
        Wav::open(&self.path, from - self.origin, until - self.origin)
    }
}

/// Queues `stretch` from `from` to `until` on `joined`, crossfading over the moment `held`
/// back from the stretch before. With `hold`, its own last moment is kept back and returned
/// for whatever follows.
fn queue(
    joined: &Player,
    held: Option<&Stretch>,
    stretch: &Stretch,
    from: f64,
    until: f64,
    hold: bool,
    fade_in: bool,
) -> Result<Option<Stretch>> {
    if let Some(held) = held {
        let start = from - HANDOVER;
        let (out, into) = (held.open(start, from)?, stretch.open(start, from)?);
        joined.append(Blend {
            frames: out.left.min(into.left) / 2,
            out,
            into,
            sample: 0,
        });
    }
    let kept = if hold { HANDOVER } else { 0.0 };
    let body = stretch.open(from, until - kept)?;
    if fade_in {
        joined.append(body.fade_in(Duration::from_millis(20)));
    } else {
        joined.append(body);
    }
    Ok(hold.then(|| stretch.clone()))
}

/// Plays the moment held back before `until` when nothing came to crossfade with.
fn release(joined: &Player, held: &Stretch, until: f64) -> Result<()> {
    joined.append(held.open(until - HANDOVER, until)?);
    Ok(())
}

/// A short range mix that plays while the whole edit's mix is still being made. Mixed from a
/// little earlier, its sound is close to the whole mix's where it plays; handovers crossfade.
struct Bridge {
    job: AudioMix,
    /// Where its file begins on the timeline, warm-up included.
    start: f64,
    end: f64,
}

impl Bridge {
    fn start(request: &Request, cache: &Path, at: f64, end: f64) -> Result<Self> {
        let start = (at - BRIDGE_WARMUP).max(0.0);
        let end = (at + BRIDGE).min(end);
        let mix = render::preview_mix(&request.project, &request.dir, Some((start, end)))?;
        let mut job = AudioMix::new(cache, None)?;
        job.start(mix.commands(&job.directory)?)?;
        Ok(Self { job, start, end })
    }
}

/// A preview mix works in `.preview-<pid>-<n>.part/`, and its lock file `.preview-<pid>-<n>.lock`
/// beside the folder lets another Studio clean interrupted jobs without touching live ones. The
/// lock is taken before the folder exists, so a folder never appears without a live lock, and it
/// sits outside the folder because Windows refuses to rename or remove a folder that holds an
/// open file.
struct AudioMix {
    child: Option<Child>,
    /// ffmpeg runs still to come after `child`: a mix of hundreds of clips takes several.
    runs: std::vec::IntoIter<Command>,
    directory: PathBuf,
    _lock: Option<File>,
    lock_path: PathBuf,
    wav: Option<PathBuf>,
}

impl AudioMix {
    fn new(cache: &Path, wav: Option<PathBuf>) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stem = format!(
            ".preview-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let lock_path = cache.join(format!("{stem}.lock"));
        let lock = File::create(&lock_path)?;
        lock.lock()?;
        // From here on, dropping the job removes what it made, also when the folder fails.
        let job = Self {
            child: None,
            runs: Vec::new().into_iter(),
            directory: cache.join(format!("{stem}.part")),
            _lock: Some(lock),
            lock_path,
            wav,
        };
        std::fs::create_dir(&job.directory)?;
        Ok(job)
    }

    fn start(&mut self, runs: Vec<Command>) -> Result<()> {
        self.runs = runs.into_iter();
        self.next_run()
    }

    fn next_run(&mut self) -> Result<()> {
        let Some(mut cmd) = self.runs.next() else {
            return Ok(());
        };
        self.child = Some(
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(File::create(self.directory.join("error"))?)
                .spawn()
                .context("starting the preview audio mix")?,
        );
        Ok(())
    }

    fn ready(&mut self) -> Result<bool> {
        let Some(status) = self.child.as_mut().unwrap().try_wait()? else {
            return Ok(false);
        };
        self.child.take();
        ensure!(
            status.success(),
            "preparing preview audio: {}",
            std::fs::read_to_string(self.directory.join("error")).unwrap_or_default()
        );
        self.next_run()?;
        if self.child.is_some() {
            return Ok(false);
        }
        if let Some(wav) = &self.wav {
            std::fs::rename(self.directory.join("mix.wav"), wav)?;
            keep_newest(wav);
        }
        Ok(true)
    }
}

impl Drop for AudioMix {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // Reaped before removing: Windows keeps a folder while a process holds a file in it.
            // A killed ffmpeg ends at once, so this does not hold up the caller.
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.directory);
        self._lock.take();
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

/// Finished preview sounds a project keeps: this edit's and two to come back to with Undo. Each
/// holds the whole edit, 11.5 MB a minute.
const PREVIEWS: usize = 3;

/// Deletes the oldest finished sounds beside `newest`, down to [`PREVIEWS`] with it.
fn keep_newest(newest: &Path) {
    let cache = newest.parent().unwrap_or(newest);
    let mut older: Vec<_> = std::fs::read_dir(cache)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path != newest)
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("preview-fast-"))
        })
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .collect();
    older.sort_unstable();
    let extra = older.len().saturating_sub(PREVIEWS - 1);
    for (_, path) in &older[..extra] {
        let _ = std::fs::remove_file(path);
    }
}

fn legacy_partial(name: &str) -> bool {
    name.strip_prefix("preview-")
        .and_then(|name| name.strip_suffix(".wav"))
        .is_some_and(|pid| {
            !pid.is_empty() && pid.len() < 16 && pid.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Removes preview work left by a Studio that is gone: a `.part` folder or `.lock` file whose lock
/// nobody holds (or that has no lock), and the old single-file partials.
fn clean_preview_cache(cache: &Path) -> Result<()> {
    std::fs::create_dir_all(cache)?;
    for entry in std::fs::read_dir(cache)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let stem = name
            .strip_suffix(".part")
            .or_else(|| name.strip_suffix(".lock"))
            .filter(|stem| stem.starts_with(".preview-"));
        if let Some(stem) = stem {
            let lock_path = cache.join(format!("{stem}.lock"));
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path);
            if lock.as_ref().is_ok_and(|file| file.try_lock().is_ok()) || lock.is_err() {
                drop(lock);
                let _ = std::fs::remove_dir_all(cache.join(format!("{stem}.part")));
                let _ = std::fs::remove_file(&lock_path);
            }
        } else if legacy_partial(&name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn preview_wav(cache: &Path, mix: &render::PreviewMix) -> Option<PathBuf> {
    mix.key
        .map(|key| cache.join(format!("preview-fast-{key:016x}.wav")))
}

fn render_request(
    request: &Request,
    generation: &AtomicU64,
    frame: &Mutex<Option<Frame>>,
    events: &mpsc::Sender<Event>,
    audio: &Mutex<PreviewAudio>,
) -> Result<Option<f64>> {
    let active = || generation.load(Ordering::Relaxed) == request.generation;
    let publish = |pixels, boxes| {
        if active() {
            if let Ok(mut slot) = frame.lock() {
                *slot = Some(Frame {
                    generation: request.generation,
                    pixels,
                    boxes,
                });
            }
            request.context.request_repaint();
        }
    };
    let cache = request.dir.join(".cache");
    clean_preview_cache(&cache)?;
    let [width, height] = request.size;
    if let Mode::Still { draft } = request.mode {
        let at = paused_frame_time(&request.project, request.at);
        let render = if draft {
            render::render_draft_frame
        } else {
            render::render_review_frame
        };
        let (pixels, boxes) = render(&request.project, &request.dir, at, width, height)?;
        publish(pixels, Some(boxes));
        return Ok(None);
    }
    let audition = matches!(request.mode, Mode::Audition { .. });
    let end = match request.mode {
        Mode::Audition { until } => until.min(request.project.duration()),
        _ => request.project.duration(),
    };
    let mut stream =
        render::FrameStream::new(&request.project, &request.dir, request.at, width, height)?;
    // Decode the first frame before starting the clock, so playback starts with a picture.
    if let Some(first) = stream.next() {
        publish(first?.1, None);
    }
    if !active() {
        return Ok(None);
    }
    // Build the mix only after publishing the first frame. A missing source elsewhere
    // in the project must not block an audition of a line that is still available.
    let (wav, pending) = {
        let full = render::preview_mix(&request.project, &request.dir, None);
        let wav = full.as_ref().ok().and_then(|mix| preview_wav(&cache, mix));
        if wav.as_ref().is_some_and(|path| path.is_file()) {
            (wav, None)
        } else if audition {
            let line =
                render::preview_mix(&request.project, &request.dir, Some((request.at, end)))?;
            (None, Some(line))
        } else {
            (wav, Some(full?))
        }
    };
    if !active() {
        return Ok(None);
    }
    // The worker, never the audio callback, cleans up range mixes that were played.
    // Declare this before the device so the WAV readers close first on Windows.
    let mut played = Vec::new();
    let device = rodio::DeviceSinkBuilder::open_default_sink()
        .context("opening the audio output; check the system sound device")?;
    let player = Arc::new(Player::connect_new(device.mixer()));
    if crate::app::flow::muted() {
        player.set_volume(0.0);
    }
    // A short spoken line can finish before a cold mix joins. Hold the clock until
    // every sample is available for this mode only.
    if audition {
        player.pause();
    }
    // Keep one audio-device clock from the start. A second player joins that same mixer
    // when the WAV is ready, seeking to this clock instead of restarting the picture.
    player.append(
        rodio::source::Zero::new(2.try_into().unwrap(), 48_000.try_into().unwrap())
            .take_duration(Duration::from_secs_f64((end - request.at).max(0.0))),
    );
    let _ = events.send(Event::Ready(
        request.generation,
        Arc::clone(&player),
        request.at,
    ));
    request.context.request_repaint();
    // Over a minute, the whole edit's mix takes long enough to hear the wait, so short
    // range mixes play until it is ready. ponytail: shorter mixes finish about as fast as a bridge.
    let bridging = !audition && pending.is_some() && request.project.duration() > 60.0;
    if let Some(mix) = pending {
        let mut state = audio
            .lock()
            .map_err(|_| anyhow::anyhow!("preview audio worker failed"))?;
        if !active() {
            return Ok(None);
        }
        if bridging {
            state.bridge = Some(Bridge::start(request, &cache, request.at, end)?);
        }
        let mut job = AudioMix::new(&cache, wav.clone())?;
        job.start(mix.commands(&job.directory)?)?;
        state.mix = Some(job);
    }
    let mut sound_started = false;
    // Sound is queued on the joined player up to this timeline time, apart from `held`: the
    // last moment of a bridge, kept back so whatever follows crossfades over it.
    let mut queued_until = request.at;
    let mut held: Option<Stretch> = None;
    let mut join_sound = || -> Result<Option<f64>> {
        if sound_started && queued_until >= end - 1e-6 {
            return Ok(None);
        }
        let mut state = audio
            .lock()
            .map_err(|_| anyhow::anyhow!("preview audio worker failed"))?;
        if !active() {
            return Ok(None);
        }
        let clock = request.at + player.get_pos().as_secs_f64();
        let dry = state.player.as_ref().is_none_or(|joined| joined.empty());
        if dry {
            held = None;
        }
        // Nothing arrived to crossfade with: play the held moment before the sound runs out.
        if let Some(stretch) = held.as_ref()
            && clock > queued_until - HANDOVER - 0.2
            && let Some(joined) = &state.player
        {
            release(joined, stretch, queued_until)?;
            held = None;
        }
        // Continue right after the queued sound; after a gap, join at the clock.
        let from = if dry { clock } else { queued_until };
        let mix_ready = match state.mix.as_mut() {
            Some(mix) => mix.ready()?,
            None => true,
        };
        let next = if mix_ready {
            // The whole mix replaces any bridge still being made.
            state.bridge = None;
            match state.mix.take().filter(|mix| mix.wav.is_none()) {
                // An audition's range mix starts at the requested time.
                Some(mix) => {
                    let stretch = Stretch {
                        path: mix.directory.join("mix.wav"),
                        origin: request.at,
                    };
                    played.push(mix);
                    Some((stretch, end))
                }
                None => Some((
                    Stretch {
                        path: wav.clone().context("preview mix did not finish")?,
                        origin: 0.0,
                    },
                    end,
                )),
            }
        } else {
            let mut next = None;
            if let Some(bridge) = state.bridge.as_mut()
                && bridge.job.ready()?
            {
                let bridge = state.bridge.take().expect("bridge checked above");
                if bridge.end > from + 1e-3 {
                    let stretch = Stretch {
                        path: bridge.job.directory.join("mix.wav"),
                        origin: bridge.start,
                    };
                    next = Some((stretch, bridge.end));
                }
                played.push(bridge.job);
            }
            // Start the next bridge before the queued sound runs out.
            if bridging
                && next.is_none()
                && state.bridge.is_none()
                && from < end
                && queued_until - clock < BRIDGE_AHEAD
            {
                state.bridge = Some(Bridge::start(request, &cache, from, end)?);
            }
            next
        };
        let Some((stretch, until)) = next else {
            return Ok(None);
        };
        // Anything short of the end may be followed by another stretch.
        let hold = until < end - 1e-6;
        let crossfade = held.is_some();
        if dry {
            let joined = Arc::new(Player::connect_new(device.mixer()));
            if crate::app::flow::muted() {
                joined.set_volume(0.0);
            }
            held = queue(&joined, None, &stretch, from, until, hold, true)?;
            state.player = Some(joined);
        } else if let Some(joined) = &state.player {
            held = queue(joined, held.as_ref(), &stretch, from, until, hold, false)?;
        }
        if std::env::var_os("VEECUT_TIMINGS").is_some() {
            eprintln!(
                "sound: {from:.3}-{until:.3} s queued at {clock:.3} s{}",
                if dry {
                    " (joined)"
                } else if crossfade {
                    " (crossfade)"
                } else {
                    ""
                }
            );
        }
        queued_until = until;
        if sound_started {
            return Ok(None);
        }
        sound_started = true;
        Ok(Some(request.started.elapsed().as_secs_f64()))
    };
    let mut video_after = None;
    let mut sound_after = join_sound()?;
    if audition {
        while sound_after.is_none() && active() {
            thread::sleep(Duration::from_millis(5));
            sound_after = join_sound()?;
        }
        if !active() {
            return Ok(None);
        }
        player.play();
    }
    let mut reported = false;
    for next in stream {
        if !active() {
            break;
        }
        let (at, pixels) = next?;
        if at >= end {
            break;
        }
        sound_after = sound_after.or(join_sound()?);
        while active() && !player.empty() && request.at + player.get_pos().as_secs_f64() < at {
            thread::sleep(Duration::from_millis(3));
        }
        if !active() || player.empty() {
            break;
        }
        let clock = request.at + player.get_pos().as_secs_f64();
        // Keep only the newest frame; decoding never builds an unbounded image queue.
        if at + 0.15 >= clock {
            publish(pixels, None);
            video_after.get_or_insert_with(|| request.started.elapsed().as_secs_f64());
        }
        if !reported && let (Some(video), Some(sound)) = (video_after, sound_after) {
            if std::env::var_os("VEECUT_TIMINGS").is_some() {
                eprintln!("first play: video after {video:.3} s, sound after {sound:.3} s");
            }
            reported = true;
        }
    }
    while active() && !player.empty() {
        sound_after = sound_after.or(join_sound()?);
        thread::sleep(Duration::from_millis(10));
    }
    if !reported
        && let (Some(video), Some(sound)) = (video_after, sound_after)
        && std::env::var_os("VEECUT_TIMINGS").is_some()
    {
        eprintln!("first play: video after {video:.3} s, sound after {sound:.3} s");
    }
    player.stop();
    Ok(active().then_some(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text and a colour are enough: no media, no ffmpeg.
    fn drawn_project(dir: &Path) -> Project {
        use veecut_engine::{
            ops::{self, Op},
            project::{TextPreset, VideoKind},
        };
        std::fs::create_dir_all(dir.join(".cache")).unwrap();
        let mut project = Project::new("Scrub", VideoKind::default(), Canvas::vertical());
        ops::apply(
            &mut project,
            &Op::AddText {
                text: "Scrub".into(),
                start: 0.0,
                duration: 4.0,
                preset: TextPreset::Card,
                position: None,
                style: None,
                anim_in: None,
                anim_out: None,
                track: None,
            },
        )
        .unwrap();
        project
    }

    #[test]
    fn a_moving_playhead_keeps_showing_new_pictures_and_ends_on_the_last_one() {
        let dir = tempfile::tempdir().unwrap();
        let project = drawn_project(dir.path());
        let ctx = egui::Context::default();
        let mut playback = Playback::new();
        let (mut due, mut at, mut asked, mut shown) = (None, 0.0, Vec::new(), Vec::new());
        let mut step = |playback: &mut Playback, due: &mut Option<Instant>, at: f64| {
            if let Some(mode) = playback.still_due(due, true, &ctx) {
                playback.request(&project, dir.path(), at, [72, 128], mode, &ctx);
                asked.push((playback.generation(), at));
            }
            if let Some(frame) = playback.frame.lock().unwrap().take()
                && frame.generation == playback.generation()
            {
                shown.push(
                    asked
                        .iter()
                        .find(|(generation, _)| *generation == frame.generation)
                        .unwrap()
                        .1,
                );
            }
            thread::sleep(Duration::from_millis(16));
            shown.clone()
        };
        // One second of a drag, moving every frame: `Studio::move_preview` marks it due.
        for _ in 0..60 {
            at += 0.05;
            due.get_or_insert_with(Instant::now);
            step(&mut playback, &mut due, at);
        }
        let moving = step(&mut playback, &mut due, at);
        assert!(moving.len() >= 5, "{moving:?}");
        assert!(
            moving.is_sorted_by(|a, b| a < b),
            "newest time wins: {moving:?}"
        );
        let wait = Instant::now();
        while step(&mut playback, &mut due, at).last() != Some(&at) {
            assert!(wait.elapsed() < Duration::from_secs(10), "no last picture");
        }
    }

    #[test]
    fn an_edit_cancels_the_picture_being_drawn() {
        let dir = tempfile::tempdir().unwrap();
        let project = drawn_project(dir.path());
        let ctx = egui::Context::default();
        let mut playback = Playback::new();
        let draw = |playback: &mut Playback, due: &mut Option<Instant>| {
            if let Some(mode) = playback.still_due(due, false, &ctx) {
                playback.request(&project, dir.path(), 1.0, [72, 128], mode, &ctx);
            }
        };
        draw(&mut playback, &mut Some(Instant::now()));
        let old = playback.generation();
        // Another playhead position waits; an edit does not.
        let mut due = Some(Instant::now());
        draw(&mut playback, &mut due);
        assert!(due.is_some() && playback.generation() == old);
        playback.stop();
        draw(&mut playback, &mut due);
        assert!(due.is_none() && playback.generation() > old);
        let wait = Instant::now();
        let shown = loop {
            assert!(wait.elapsed() < Duration::from_secs(10), "no picture");
            if let Some(frame) = playback.frame.lock().unwrap().take() {
                break frame.generation;
            }
            thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(shown, playback.generation());
    }

    #[test]
    fn slow_sources_get_drafts_while_dragging_and_the_exact_frame_after() {
        let ctx = egui::Context::default();
        let mut playback = Playback::new();
        let now = || Some(Instant::now());
        let kind = |mode| match mode {
            Some(Mode::Still { draft }) => Some(draft),
            _ => None,
        };
        // A drag starts exact; only a slow exact still turns the rest of it into drafts.
        assert_eq!(
            kind(playback.still_due(&mut now(), true, &ctx)),
            Some(false)
        );
        playback.slow.store(true, Ordering::Relaxed);
        assert_eq!(kind(playback.still_due(&mut now(), true, &ctx)), Some(true));
        playback.drafted = true;
        // Held still, the draft stays. Released, the exact frame follows by itself, once.
        assert_eq!(kind(playback.still_due(&mut None, true, &ctx)), None);
        let mut due = None;
        assert_eq!(kind(playback.still_due(&mut due, false, &ctx)), Some(false));
        assert_eq!(kind(playback.still_due(&mut due, false, &ctx)), None);
        assert_eq!(
            kind(playback.still_due(&mut now(), true, &ctx)),
            Some(false)
        );
    }

    #[test]
    fn stopping_preview_stops_joined_sound_without_waiting_for_video() {
        let (player, mut samples) = Player::new();
        player.append(rodio::source::SineWave::new(440.0));
        assert!(samples.by_ref().take(100).any(|sample| sample != 0.0));
        let mut audio = PreviewAudio {
            player: Some(Arc::new(player)),
            ..Default::default()
        };
        audio.stop();
        // Rodio checks its stop control every 5 ms; no video worker is running here.
        for _ in 0..480 {
            samples.next();
        }
        assert!(samples.take(100).all(|sample| sample == 0.0));
        assert!(audio.player.is_none());
    }

    #[test]
    fn a_handover_crossfades_without_a_jump_and_keeps_every_sample_in_place() {
        let dir = tempfile::tempdir().unwrap();
        // The same tone, the second copy three samples late, as separately mixed audio can be.
        let tone = |name: &str, late: f64| {
            let path = dir.path().join(name);
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut wav = hound::WavWriter::create(&path, spec).unwrap();
            for n in 0..96_000 {
                let t = (n as f64 - late) / 48_000.0;
                let v = (0.5 * (std::f64::consts::TAU * 440.0 * t).sin() * 32767.0) as i16;
                wav.write_sample(v).unwrap();
                wav.write_sample(v).unwrap();
            }
            wav.finalize().unwrap();
            Stretch { path, origin: 0.0 }
        };
        let (a, b) = (tone("a.wav", 0.0), tone("b.wav", 3.0));
        let left = |stretch: &Stretch, at: usize| -> f32 {
            let at = at as f64 / 48_000.0;
            stretch.open(at, at + 1.0).unwrap().next().unwrap()
        };
        let (player, samples) = Player::new();
        let held = queue(&player, None, &a, 0.0, 1.0, true, false).unwrap();
        assert!(held.is_some());
        queue(&player, held.as_ref(), &b, 1.0, 2.0, false, false).unwrap();
        let out: Vec<f32> = samples.step_by(2).take(96_000).collect();
        // Before the handover it is the first stretch, after it the second, sample for sample.
        for at in [10_000, 46_000, 50_000, 90_000] {
            let want = if at < 47_040 {
                left(&a, at)
            } else {
                left(&b, at)
            };
            assert!(
                (out[at] - want).abs() < 1e-6,
                "sample {at}: {} vs {want}",
                out[at]
            );
        }
        // Across it no step is bigger than the tone's own: a cut would jump about three times that.
        let slope = 0.5 * std::f32::consts::TAU * 440.0 / 48_000.0;
        let jump = (46_000..49_000)
            .map(|i| (out[i + 1] - out[i]).abs())
            .fold(0f32, f32::max);
        assert!(jump < slope * 1.2, "jump {jump}, tone slope {slope}");
    }

    /// Run with VEECUT_PLAY_PROJECT=/path/to/project.json and VEECUT_TIMINGS=1;
    /// VEECUT_PLAY_AT starts playback at that many seconds.
    #[test]
    #[ignore = "requires a copied project and an audio output device"]
    fn preview_first_play_benchmark() {
        let path = PathBuf::from(std::env::var_os("VEECUT_PLAY_PROJECT").expect("project path"));
        let at: f64 = std::env::var("VEECUT_PLAY_AT").map_or(0.0, |at| at.parse().unwrap());
        let mut project = Project::load(&path).unwrap();
        let dir = path.parent().unwrap();
        let mix = render::preview_mix(&project, dir, None).unwrap();
        let wav = preview_wav(&dir.join(".cache"), &mix).unwrap();
        assert!(!wav.exists(), "benchmark requires a cold preview cache");
        let mut playback = Playback::new();
        let started = Instant::now();
        playback.request(
            &project,
            dir,
            at,
            preview_size(&project.canvas, 640),
            Mode::Play,
            &egui::Context::default(),
        );
        let mut first_frame = None;
        loop {
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "playback timed out"
            );
            while let Ok(event) = playback.events.try_recv() {
                match event {
                    Event::Ready(_, player, from) => {
                        playback.player = Some(player);
                        playback.from = from;
                    }
                    Event::Error(_, error) => panic!("{error}"),
                    _ => {}
                }
            }
            if playback
                .frame
                .lock()
                .is_ok_and(|mut frame| frame.take().is_some())
            {
                first_frame.get_or_insert(started.elapsed());
            }
            if wav.is_file() && playback.position().is_some_and(|now| now > at + 2.0) {
                // Let the video worker publish its sound-join timing, then close normally.
                thread::sleep(Duration::from_millis(250));
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let first = first_frame.expect("a frame was displayed").as_secs_f64();
        println!("first preview frame after {first:.3} s");
        assert!(first < 1.2, "first frame took {first:.3} s");
        drop(playback);

        // A visual edit must use that exact file, not launch another mix.
        project.look.brightness = 0.05;
        let changed = render::preview_mix(&project, dir, None).unwrap();
        assert_eq!(
            preview_wav(&dir.join(".cache"), &changed).as_ref(),
            Some(&wav)
        );
        let written = wav.metadata().unwrap().modified().unwrap();
        let mut replay = Playback::new();
        replay.request(
            &project,
            dir,
            0.0,
            preview_size(&project.canvas, 640),
            Mode::Play,
            &egui::Context::default(),
        );
        let Event::Ready(_, player, _) =
            replay.events.recv_timeout(Duration::from_secs(10)).unwrap()
        else {
            panic!("could not replay after a picture edit");
        };
        let resumed = Instant::now();
        while player.get_pos() < Duration::from_millis(350) {
            assert!(resumed.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(replay.audio.lock().unwrap().player.is_some());
        drop(replay);
        assert_eq!(wav.metadata().unwrap().modified().unwrap(), written);
        assert!(
            !std::fs::read_dir(dir.join(".cache"))
                .unwrap()
                .any(|entry| entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".part"))
        );
    }

    #[test]
    fn preview_cancel_unlinks_partial_output() {
        let cache = tempfile::tempdir().unwrap();
        let mut job = AudioMix::new(cache.path(), Some(cache.path().join("complete.wav"))).unwrap();
        let directory = job.directory.clone();
        let mut command = veecut_engine::media::ffmpeg_command().unwrap();
        command
            .args([
                "-y",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
            ])
            .arg(directory.join("mix.wav"));
        job.start(vec![command]).unwrap();
        drop(job);
        assert!(!directory.exists());
        assert!(!cache.path().join("complete.wav").exists());
        // Nothing at all is left: no folder, no lock.
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    /// Mixes a moment of silence in two ffmpeg runs and waits until it is kept as `wav`.
    fn mix_in_two_runs(cache: &Path, wav: &Path) {
        let mut job = AudioMix::new(cache, Some(wav.to_owned())).unwrap();
        let batch = job.directory.join("batch-0.w64");
        let run = |input: &str, out: &Path| {
            let mut command = veecut_engine::media::ffmpeg_command().unwrap();
            command.args(["-f", input, "-t", "0.1", "-i"]);
            if input == "lavfi" {
                command.arg("anullsrc=r=48000:cl=stereo");
            } else {
                command.arg(&batch);
            }
            command.arg(out);
            command
        };
        let runs = vec![
            run("lavfi", &batch),
            run("w64", &job.directory.join("mix.wav")),
        ];
        job.start(runs).unwrap();
        while !job.ready().unwrap() {
            assert!(!wav.exists(), "ready before the last run");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_mix_in_several_runs_is_kept_after_the_last() {
        let cache = tempfile::tempdir().unwrap();
        let wav = cache.path().join("complete.wav");
        mix_in_two_runs(cache.path(), &wav);
        assert_eq!(hound::WavReader::open(&wav).unwrap().duration(), 4_800);
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 1);
    }

    #[test]
    fn ten_edits_leave_the_newest_three_preview_sounds() {
        let cache = tempfile::tempdir().unwrap();
        let sound = |key: u64| cache.path().join(format!("preview-fast-{key:016x}.wav"));
        std::fs::write(cache.path().join("frame-1.00.png"), b"").unwrap();
        for key in (0..10).rev() {
            mix_in_two_runs(cache.path(), &sound(key));
        }
        let kept: Vec<_> = (0..10).filter(|&key| sound(key).is_file()).collect();
        assert_eq!(kept, [0, 1, 2]);
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 4);
    }

    #[test]
    fn preview_cleanup_removes_only_abandoned_work() {
        assert!(legacy_partial("preview-81239.wav"));
        assert!(!legacy_partial("preview-0123456789012345.wav"));
        assert!(!legacy_partial("preview-fast-0123456789abcdef.wav"));
        assert!(!legacy_partial("recording.wav"));
        let cache = tempfile::tempdir().unwrap();
        let stale = cache.path().join(".preview-stale.part");
        let live = cache.path().join(".preview-live.part");
        for dir in [&stale, &live] {
            std::fs::create_dir(dir).unwrap();
            File::create(dir.join("mix.wav")).unwrap();
        }
        File::create(cache.path().join(".preview-stale.lock")).unwrap();
        let lock = File::create(cache.path().join(".preview-live.lock")).unwrap();
        lock.lock().unwrap();
        // A lock left without its folder by a crash goes too.
        let orphan = cache.path().join(".preview-orphan.lock");
        File::create(&orphan).unwrap();
        let legacy = cache.path().join("preview-81239.wav");
        let complete = cache.path().join("preview-fast-0123456789abcdef.wav");
        File::create(&legacy).unwrap();
        File::create(&complete).unwrap();
        clean_preview_cache(cache.path()).unwrap();
        assert!(!stale.exists() && !cache.path().join(".preview-stale.lock").exists());
        assert!(!orphan.exists());
        assert!(!legacy.exists());
        assert!(live.exists());
        assert!(complete.exists());
        lock.unlock().unwrap();
        drop(lock);
        clean_preview_cache(cache.path()).unwrap();
        assert!(!live.exists());
    }

    #[test]
    fn preview_keeps_the_exact_canvas_ratio_at_open_and_resize() {
        let vertical = Canvas::vertical();
        assert_eq!(preview_size(&vertical, 480), [270, 480]);
        assert!(!matches_canvas(&vertical, [480, 270]));

        for canvas in [vertical, Canvas::landscape(), Canvas::new(1010, 778)] {
            for edge in [106, 480, 640] {
                let size = preview_size(&canvas, edge);
                assert!(matches_canvas(&canvas, size.map(|n| n as usize)));
            }
        }
    }
}
