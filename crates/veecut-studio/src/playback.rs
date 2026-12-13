use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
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
    duration: Duration,
}

impl Wav {
    fn open(path: &Path, from: f64) -> Result<Self> {
        let mut reader = hound::WavReader::open(path).context("opening the preview audio cache")?;
        let spec = reader.spec();
        ensure!(
            spec.channels == 2 && spec.sample_rate == 48_000 && spec.bits_per_sample == 16,
            "preview audio must be 48 kHz stereo 16-bit WAV"
        );
        let total = reader.duration();
        let start = ((from.max(0.0) * 48_000.0) as u32).min(total);
        reader.seek(start)?;
        Ok(Self {
            samples: reader.into_samples(),
            duration: Duration::from_secs_f64(f64::from(total - start) / 48_000.0),
        })
    }
}

impl Iterator for Wav {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        self.samples
            .next()
            .and_then(Result::ok)
            .map(|sample| f32::from(sample) / 32768.0)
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
    Still,
    Play,
    Audition { until: f64 },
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
    audio: Arc<Mutex<PreviewAudio>>,
    pub player: Option<Arc<Player>>,
    pub from: f64,
    pub playing: bool,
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
                request.context.request_repaint();
            }
        });
        Self {
            tx,
            pending,
            events,
            frame,
            generation,
            audio,
            player: None,
            from: 0.0,
            playing: false,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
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
        self.playing = !matches!(mode, Mode::Still);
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

/// A short range mix that plays while the whole edit's mix is still being made. Its sound
/// matches the whole mix's where it plays, so either can follow the other without a click.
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
        job.start(mix.command(&job.directory.join("mix.wav")))?;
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
            directory: cache.join(format!("{stem}.part")),
            _lock: Some(lock),
            lock_path,
            wav,
        };
        std::fs::create_dir(&job.directory)?;
        Ok(job)
    }

    fn start(&mut self, mut cmd: Command) -> Result<()> {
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
        if let Some(wav) = &self.wav {
            std::fs::rename(self.directory.join("mix.wav"), wav)?;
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
    let publish = |pixels| {
        if active() {
            if let Ok(mut slot) = frame.lock() {
                *slot = Some(Frame {
                    generation: request.generation,
                    pixels,
                });
            }
            request.context.request_repaint();
        }
    };
    let cache = request.dir.join(".cache");
    clean_preview_cache(&cache)?;
    let [width, height] = request.size;
    if matches!(request.mode, Mode::Still) {
        let at = paused_frame_time(&request.project, request.at);
        publish(render::render_frame(
            &request.project,
            &request.dir,
            at,
            width,
            height,
        )?);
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
        publish(first?.1);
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
        job.start(mix.command(&job.directory.join("mix.wav")))?;
        state.mix = Some(job);
    }
    let mut sound_started = false;
    // Sound is queued on the joined player up to this timeline time.
    let mut queued_until = request.at;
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
                    let source = Wav::open(&mix.directory.join("mix.wav"), from - request.at)?;
                    played.push(mix);
                    Some((source, end))
                }
                None => Some((
                    Wav::open(wav.as_deref().context("preview mix did not finish")?, from)?,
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
                    let source =
                        Wav::open(&bridge.job.directory.join("mix.wav"), from - bridge.start)?;
                    next = Some((source, bridge.end));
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
        let Some((source, until)) = next else {
            return Ok(None);
        };
        let take = Duration::from_secs_f64((until - from).max(0.0));
        if dry {
            let joined = Arc::new(Player::connect_new(device.mixer()));
            if crate::app::flow::muted() {
                joined.set_volume(0.0);
            }
            joined.append(
                source
                    .take_duration(take)
                    .fade_in(Duration::from_millis(20)),
            );
            state.player = Some(joined);
        } else if let Some(joined) = &state.player {
            joined.append(source.take_duration(take));
        }
        if std::env::var_os("VEECUT_TIMINGS").is_some() {
            eprintln!(
                "sound: {from:.3}-{until:.3} s queued at {clock:.3} s{}",
                if dry { " (joined)" } else { "" }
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
            publish(pixels);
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
        job.start(command).unwrap();
        drop(job);
        assert!(!directory.exists());
        assert!(!cache.path().join("complete.wav").exists());
        // Nothing at all is left: no folder, no lock.
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0);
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
