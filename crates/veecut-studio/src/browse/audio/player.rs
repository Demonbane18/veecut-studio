//! Hearing one thing at a time, apart from the preview: a file, a voice that comes with VeeCut, or
//! a song right from where a search found it. Pressing it again stops it, and so does anything
//! else that starts to play.
use std::{
    io::{Read, Write as _},
    process::{Child, Stdio},
    sync::{
        Arc, LazyLock, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use super::super::*;
use veecut_engine::media;

const RATE: u32 = 48_000;
/// A fifth of a second of 16-bit stereo.
const BLOCK: usize = RATE as usize / 5 * 4;
/// This many blocks wait at most, so a long song is not decoded at once.
const AHEAD: usize = 10;
/// Nobody listens to more than this of a search result before choosing.
const MOST: u64 = 80 * 1024 * 1024;

/// What to hear.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum Heard {
    File(PathBuf),
    /// A sound file that comes with VeeCut.
    Bundled(&'static [u8]),
    /// The http(s) address of a sound file.
    Web(String),
}

#[derive(Default)]
pub(in crate::app) struct Player {
    now: Option<Playing>,
}

struct Playing {
    /// The row or card it belongs to.
    id: String,
    shared: Arc<Shared>,
    job: Job<()>,
}

/// Between the window and the thread that plays.
#[derive(Default)]
struct Shared {
    over: AtomicBool,
    /// Set when the first sound comes out.
    began: OnceLock<Instant>,
    speaker: OnceLock<rodio::Player>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.shared.over.store(true, Relaxed);
        if let Some(speaker) = self.shared.speaker.get() {
            speaker.stop();
        }
    }
}

impl Player {
    /// Plays `what` for the row `id`, or stops it when that is what plays.
    pub fn toggle(&mut self, id: &str, what: Heard) {
        if self.playing(id) {
            self.now = None;
        } else {
            self.play(id, what);
        }
    }

    pub fn play(&mut self, id: &str, what: Heard) {
        // The old one is silent before the new one starts.
        self.now = None;
        let shared = Arc::<Shared>::default();
        let theirs = Arc::clone(&shared);
        self.now = Some(Playing {
            id: id.into(),
            shared,
            job: Job::spawn(move |_| play(&what, &theirs)),
        });
    }

    pub fn stop(&mut self) {
        self.now = None;
    }

    pub fn playing(&self, id: &str) -> bool {
        self.now.as_ref().is_some_and(|now| now.id == id)
    }

    /// How many seconds of the row `id` were heard. None while it is silent, zero while it loads.
    pub fn at(&self, id: &str) -> Option<f64> {
        let now = self.now.as_ref().filter(|now| now.id == id)?;
        let began = now.shared.began.get();
        Some(began.map_or(0.0, |began| began.elapsed().as_secs_f64()))
    }

    /// Whether something is heard, or about to be.
    pub fn active(&self) -> bool {
        self.now.is_some()
    }

    /// Clears what came to its end, and says why something could not be played.
    pub fn poll(&mut self) -> Option<String> {
        let result = self.now.as_mut()?.job.finished()?;
        self.now = None;
        result.err()
    }
}

/// Ends a program with whoever started it.
struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn play(what: &Heard, shared: &Shared) -> Result<()> {
    let mut decoder = media::ffmpeg_command()?;
    decoder.arg("-i");
    let mut source: Option<Box<dyn Read + Send>> = None;
    match what {
        Heard::File(path) => decoder.arg(path),
        Heard::Bundled(bytes) => {
            source = Some(Box::new(*bytes));
            decoder.arg("pipe:0")
        }
        Heard::Web(url) => {
            source = Some(Box::new(open(url)?));
            decoder.arg("pipe:0")
        }
    };
    decoder.args(["-map", "0:a:0", "-f", "s16le", "-ac", "2", "-ar"]);
    decoder.args([&RATE.to_string(), "pipe:1"]);
    decoder.stdin(match source {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    });
    decoder.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut decoder = Program(decoder.spawn().context("starting ffmpeg")?);
    if let (Some(mut source), Some(mut to)) = (source, decoder.0.stdin.take()) {
        // It ends when the file does, or when the decoder is gone.
        thread::spawn(move || {
            let mut block = vec![0; 64 * 1024];
            while let Ok(read @ 1..) = source.read(&mut block) {
                if to.write_all(&block[..read]).is_err() {
                    break;
                }
            }
        });
    }
    let mut sound = decoder.0.stdout.take().context("ffmpeg has no output")?;
    let mut device = None;
    let mut queued = 0;
    let mut block = vec![0; BLOCK];
    loop {
        let read = fill(&mut sound, &mut block)?;
        if shared.over.load(Relaxed) {
            return Ok(());
        }
        if read == 0 {
            break;
        }
        let samples = block[..read]
            .as_chunks()
            .0
            .iter()
            .map(|two| f32::from(i16::from_le_bytes(*two)) / 32768.0);
        // Tests, and Studio while it takes pictures of itself, stay silent and need no device.
        if !quiet() {
            let speaker = match shared.speaker.get() {
                Some(speaker) => speaker,
                None => {
                    let open = rodio::DeviceSinkBuilder::open_default_sink()
                        .context("opening the audio output; check the system sound device")?;
                    let open = device.insert(open);
                    let speaker = rodio::Player::connect_new(open.mixer());
                    shared.speaker.get_or_init(|| speaker)
                }
            };
            speaker.append(rodio::buffer::SamplesBuffer::new(
                2.try_into().expect("stereo is nonzero"),
                RATE.try_into().expect("the rate is nonzero"),
                samples.collect::<Vec<_>>(),
            ));
        }
        shared.began.get_or_init(Instant::now);
        queued += read;
        crate::wake();
        while left(shared, queued) > AHEAD {
            if shared.over.load(Relaxed) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    anyhow::ensure!(queued > 0, "there is no sound in it");
    while left(shared, queued) > 0 && !shared.over.load(Relaxed) {
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// The blocks that were not heard yet.
fn left(shared: &Shared, queued: usize) -> usize {
    match shared.speaker.get() {
        Some(speaker) => speaker.len(),
        None => {
            let heard = shared
                .began
                .get()
                .map_or(0.0, |b| b.elapsed().as_secs_f64());
            let bytes = (heard * f64::from(RATE)) as usize * 4;
            queued.saturating_sub(bytes).div_ceil(BLOCK)
        }
    }
}

fn quiet() -> bool {
    flow::muted() || std::env::var_os("VEECUT_STUDIO_SHOTS").is_some()
}

/// Reads until `block` is full or the sound is over.
fn fill(from: &mut impl Read, block: &mut [u8]) -> std::io::Result<usize> {
    let mut read = 0;
    while read < block.len() {
        match from.read(&mut block[read..])? {
            0 => break,
            n => read += n,
        }
    }
    Ok(read)
}

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .user_agent("VeeCutStudio/0.1 (https://github.com/Demonbane18/veecut-studio)")
        .timeout_connect(Some(Duration::from_secs(4)))
        .timeout_recv_response(Some(Duration::from_secs(8)))
        .max_redirects(4)
        .build()
        .into()
});

fn open(url: &str) -> Result<impl Read + Send + use<>> {
    anyhow::ensure!(
        url.starts_with("https://") || url.starts_with("http://"),
        "this address is not on the web"
    );
    let answer = HTTP.get(url).call().map_err(|error| match error {
        ureq::Error::StatusCode(code) => anyhow::anyhow!("the server answered HTTP {code}"),
        ureq::Error::Timeout(_) => anyhow::anyhow!("the server did not answer in time"),
        other => anyhow::anyhow!("no connection: {other}"),
    })?;
    Ok(answer.into_body().into_with_config().limit(MOST).reader())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Half a second of a tone.
    fn tone(dir: &Path) -> PathBuf {
        let path = dir.join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..4_000 {
            wav.write_sample(((i as f32 * 0.3).sin() * 9_000.0) as i16)
                .unwrap();
        }
        wav.finalize().unwrap();
        path
    }

    fn until(player: &mut Player, done: impl Fn(&Player) -> bool) -> Option<String> {
        let began = Instant::now();
        loop {
            let error = player.poll();
            if error.is_some() || done(player) {
                return error;
            }
            assert!(began.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn one_sound_plays_at_a_time_and_ends_by_itself() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = Heard::File(tone(dir.path()));
        let mut player = Player::default();
        player.toggle("one", file.clone());
        until(&mut player, |p| p.at("one").is_some_and(|at| at > 0.0));
        // Another one takes its place, and pressed again it stops.
        player.toggle("two", file.clone());
        assert!(!player.playing("one") && player.playing("two"));
        player.toggle("two", file.clone());
        assert!(!player.active());
        player.toggle("two", file);
        let began = Instant::now();
        assert_eq!(until(&mut player, |p| !p.active()), None);
        assert!(began.elapsed() > Duration::from_millis(450));
        // What cannot be heard says why.
        let not_sound = dir.path().join("words.txt");
        std::fs::write(&not_sound, "hello").unwrap();
        player.toggle("three", Heard::File(not_sound));
        assert!(until(&mut player, |p| !p.active()).is_some());
    }

    #[test]
    fn a_search_result_plays_from_the_web_and_a_file_is_not_an_address() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sound = std::fs::read(tone(dir.path())).unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/tone.wav", server.local_addr().unwrap());
        let serve = thread::spawn(move || {
            let (mut to, _) = server.accept().unwrap();
            let _ = to.read(&mut [0; 2048]).unwrap();
            let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", sound.len());
            to.write_all(head.as_bytes()).unwrap();
            to.write_all(&sound).unwrap();
        });
        let mut player = Player::default();
        player.play("found", Heard::Web(url));
        let heard = until(&mut player, |p| p.at("found").is_some_and(|at| at > 0.0));
        assert_eq!(heard, None);
        serve.join().unwrap();
        player.play("found", Heard::Web("file:///etc/hosts".into()));
        assert!(until(&mut player, |p| !p.active()).is_some());
    }
}
