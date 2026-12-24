//! ZONOS3-Mini, the voice model that speaks Filipino too. llama.cpp's `llama-server` runs it as a
//! program of its own: VeeCut starts it for a voice-over, keeps it between the lines and ends it
//! afterwards. It answers this computer alone, and only to requests with its key.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use serde_json::{Value, json};

use super::{Sound, post, read_wav};
use crate::agent::{Group, spawn_group};
use crate::generate::Stop;

/// What the model runs from.
#[derive(Clone)]
pub(super) struct Files {
    pub program: PathBuf,
    pub model: PathBuf,
    pub projector: PathBuf,
}

/// Whose voice it is.
pub(super) enum Speaker {
    /// One of the model's own.
    Own(&'static str),
    /// The voice in this recording.
    Like(PathBuf),
}

pub(super) struct Zonos {
    files: Files,
    server: Option<Server>,
    /// Keep off the graphics chip.
    slow: bool,
    /// One VeeCut at a time has the model in memory.
    _turn: std::fs::File,
}

impl Zonos {
    pub(super) fn new(files: Files, progress: &mut dyn FnMut(&str), cancel: &Stop) -> Result<Self> {
        let lock = files.model.with_file_name("in-use.lock");
        let (turn, _) = crate::download::take_turn(&lock, cancel, &mut || {
            progress("Waiting for another VeeCut that is making a voice-over")
        })?;
        Ok(Zonos {
            files,
            server: None,
            slow: false,
            _turn: turn,
        })
    }

    /// Ends the server and gives its two gigabytes back. The next line starts it again.
    pub(super) fn rest(&mut self) {
        self.server = None;
    }

    pub(super) fn say(
        &mut self,
        text: &str,
        speaker: &Speaker,
        seed: u32,
        cancel: &Stop,
    ) -> Result<Sound> {
        let mut request = json!({"input": text, "seed": seed});
        match speaker {
            Speaker::Own(name) => request["voice"] = json!(name),
            Speaker::Like(recording) => {
                let bytes = std::fs::read(recording)
                    .with_context(|| format!("reading {}", recording.display()))?;
                request["speaker_ref_b64"] =
                    json!(base64::engine::general_purpose::STANDARD.encode(bytes));
            }
        }
        let first = self.ask(&request, cancel);
        // A graphics chip with too little memory takes the server down with it. The processor is
        // slower, and there on every computer.
        if first.is_err() && self.server.is_none() && !self.slow && !cancel.is_stopped() {
            self.slow = true;
            return self.ask(&request, cancel);
        }
        first
    }

    fn ask(&mut self, request: &Value, cancel: &Stop) -> Result<Sound> {
        let mut server = match self.server.take() {
            Some(server) => server,
            None => Server::start(&self.files, self.slow, cancel)?,
        };
        // Without an answer the server is dropped here, which ends it.
        let (status, body) = server.ask(request, cancel)?;
        ensure!(status < 500, "the voice model failed: {}", reason(&body));
        self.server = Some(server);
        ensure!(
            status == 200,
            "the voice model refused a line: {}",
            reason(&body)
        );
        read_wav(&body)
    }
}

/// The message in an error answer.
fn reason(body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| Some(v["error"]["message"].as_str()?.to_string()))
        .unwrap_or_else(|| "it gave no reason".into())
}

struct Server {
    child: Child,
    group: Group,
    address: String,
    key: String,
    log: tempfile::NamedTempFile,
    /// Closes when VeeCut ends, however it ends; see [`WATCH`].
    _life: Option<ChildStdin>,
}

/// Runs a program that ends when its input closes, which it does even when VeeCut is killed.
#[cfg(unix)]
const WATCH: &str = r#"exec 3<&0
( cat <&3 >/dev/null; kill -9 $$ ) &
exec 3<&- "$@" </dev/null"#;

impl Server {
    fn start(files: &Files, slow: bool, cancel: &Stop) -> Result<Self> {
        /// A slow disk needs a while for two gigabytes.
        const LOADING: Duration = Duration::from_secs(180);
        // Free now, and taken again a moment later. When another program gets it in between, the
        // server ends at once and the second try has a new one.
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        // Two hashers with keys from the system's random numbers.
        let key = || RandomState::new().build_hasher().finish();
        let key = format!("{:016x}{:016x}", key(), key());
        let log = tempfile::NamedTempFile::new()?;

        #[cfg(unix)]
        let mut command = {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", WATCH, "sh"]).arg(&files.program);
            command
        };
        #[cfg(not(unix))]
        let mut command = Command::new(&files.program);
        for (name, _) in std::env::vars_os() {
            // Settings somebody made for a llama.cpp of their own.
            if name
                .to_str()
                .is_some_and(|n| n.starts_with("LLAMA_") || n.starts_with("GGML_"))
            {
                command.env_remove(name);
            }
        }
        command
            .arg("-m")
            .arg(&files.model)
            .arg("--mmproj")
            .arg(&files.projector)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--no-ui", "--offline", "-np", "1", "--cache-ram", "0"])
            .args(["-c", "4096"])
            .env("LLAMA_API_KEY", &key)
            .stdin(Stdio::piped())
            .stdout(log.reopen()?)
            .stderr(log.reopen()?);
        if slow {
            command.args(["--device", "none"]);
        }
        let (mut child, group) = spawn_group(&mut command, true)
            .with_context(|| format!("starting {}", files.program.display()))?;
        let mut server = Server {
            _life: child.stdin.take(),
            child,
            group,
            address: format!("http://127.0.0.1:{port}"),
            key,
            log,
        };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(2)))
            .build()
            .into();
        let health = format!("{}/health", server.address);
        let began = Instant::now();
        // It answers with an error for as long as it reads the model.
        while agent.get(&health).call().is_err() {
            server.check(cancel)?;
            ensure!(
                began.elapsed() < LOADING,
                "the voice model did not start within {} seconds",
                LOADING.as_secs()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        server.check(cancel)?;
        Ok(server)
    }

    fn ask(&mut self, request: &Value, cancel: &Stop) -> Result<(u16, Vec<u8>)> {
        let headers = [("Authorization", format!("Bearer {}", self.key))];
        let url = format!("{}/tts", self.address);
        let answer = post(&url, &headers, request, &mut || self.check(cancel));
        if answer.is_err() {
            // The connection breaks a moment before the server is gone, and its log says more.
            for _ in 0..20 {
                self.check(cancel)?;
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        answer
    }

    /// An error once the person cancelled or the server is gone.
    fn check(&mut self, cancel: &Stop) -> Result<()> {
        ensure!(!cancel.is_stopped(), "cancelled");
        if self.child.try_wait()?.is_some() {
            bail!("the voice model stopped: {}", last_words(self.log.path()));
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Even when the server is gone already, the watcher of `_life` keeps the group's number.
        self.group.kill();
        let _ = self.child.wait();
    }
}

/// Why a server ended: the last line of its log that names an error, else its last line.
fn last_words(log: &Path) -> String {
    let text = std::fs::read(log).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    let last = lines.next().unwrap_or("it gave no reason");
    let named = |line: &str| line.contains("error") || line.contains("failed");
    let line = std::iter::once(last).chain(lines).find(|line| named(line));
    line.unwrap_or(last).chars().take(300).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// The fake `llama-server`: this test program, started again by the script [`files`] writes.
    /// It is the real one's stand-in for `/health`, the key and `/tts`.
    #[test]
    fn fake_server() {
        let (Ok(args), Ok(mode)) = (std::env::var("FAKE_ARGS"), std::env::var("FAKE_MODE")) else {
            return;
        };
        let port = args.split("--port ").nth(1).unwrap();
        let port: u16 = port.split(' ').next().unwrap().parse().unwrap();
        let key = std::env::var("LLAMA_API_KEY").unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        let wav = tempfile::NamedTempFile::new().unwrap();
        let sound = Sound {
            samples: vec![0.5; 4_410],
            rate: 44_100,
        };
        crate::speak::write_wav(wav.path(), &sound).unwrap();
        let wav = std::fs::read(wav.path()).unwrap();
        let mut answered = 0;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = String::new();
            let mut buf = [0; 4096];
            // The body is one line of JSON, sent after the headers.
            while !(request.starts_with("GET") && request.contains("\r\n\r\n")
                || request.ends_with('}'))
            {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                request.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let mut reply = |status: &str, body: &[u8]| {
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            };
            if request.starts_with("GET /health") {
                reply("200 OK", b"{}");
                continue;
            }
            if !request.contains(&format!("Bearer {key}")) {
                reply(
                    "401 Unauthorized",
                    br#"{"error":{"message":"Invalid API Key"}}"#,
                );
                continue;
            }
            let dies = match mode.as_str() {
                "dies on the graphics chip" => !args.contains("--device none"),
                "dies after one line" => answered == 1,
                _ => false,
            };
            if dies {
                eprintln!("load: ready\nggml: error: out of memory\nbye");
                std::process::exit(1);
            }
            if mode == "says nothing" {
                std::thread::sleep(Duration::from_secs(60));
            }
            if request.contains("nobody") {
                reply(
                    "400 Bad Request",
                    br#"{"error":{"message":"unknown voice"}}"#,
                );
                continue;
            }
            answered += 1;
            reply("200 OK", &wav);
        }
    }

    /// A folder with a program that behaves as `mode` says, noting how it was started.
    fn files(dir: &Path, mode: &str) -> Files {
        let program = dir.join("llama-server");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nFAKE_ARGS=\"$*\" FAKE_MODE='{mode}' exec '{}' --exact speak::zonos::tests::fake_server --nocapture\n",
            dir.join("starts").display(),
            std::env::current_exe().unwrap().display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Files {
            program,
            model: dir.join("model.gguf"),
            projector: dir.join("projector.gguf"),
        }
    }

    fn starts(dir: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(dir.join("starts")).unwrap();
        text.lines().map(str::to_string).collect()
    }

    fn say(zonos: &mut Zonos, voice: &'static str) -> Result<Sound> {
        zonos.say("Kumusta.", &Speaker::Own(voice), 0, &Stop::default())
    }

    #[test]
    fn one_server_says_every_line_and_ends_with_the_voice_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut zonos = Zonos::new(files(dir.path(), ""), &mut |_| {}, &Stop::default()).unwrap();
        for _ in 0..3 {
            assert_eq!(say(&mut zonos, "Ximena").unwrap().samples.len(), 4_410);
        }
        // A refusal is no reason to start another one.
        let error = say(&mut zonos, "nobody").unwrap_err().to_string();
        assert!(error.contains("unknown voice"), "{error}");
        say(&mut zonos, "Ximena").unwrap();
        assert_eq!(starts(dir.path()).len(), 1);
        let pid = zonos.server.as_ref().unwrap().child.id() as libc::pid_t;
        drop(zonos);
        // SAFETY: signal 0 only asks whether the process is there.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "it still runs");
    }

    #[test]
    fn a_server_that_dies_is_started_again_without_the_graphics_chip() {
        let dir = tempfile::tempdir().unwrap();
        let program = files(dir.path(), "dies on the graphics chip");
        let mut zonos = Zonos::new(program, &mut |_| {}, &Stop::default()).unwrap();
        for _ in 0..2 {
            say(&mut zonos, "Ximena").unwrap();
        }
        let starts = starts(dir.path());
        assert_eq!(starts.len(), 2, "{starts:?}");
        assert!(!starts[0].contains("--device none") && starts[1].contains("--device none"));
    }

    #[test]
    fn a_server_that_keeps_dying_is_an_error_with_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let program = files(dir.path(), "dies after one line");
        let mut zonos = Zonos::new(program, &mut |_| {}, &Stop::default()).unwrap();
        // The first one says a line and dies at the next; so does the second.
        for _ in 0..2 {
            say(&mut zonos, "Ximena").unwrap();
        }
        let error = say(&mut zonos, "Ximena").unwrap_err().to_string();
        assert!(error.contains("ggml: error: out of memory"), "{error}");
        assert_eq!(starts(dir.path()).len(), 2);
    }

    #[test]
    fn cancel_ends_a_line_and_its_server_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let program = files(dir.path(), "says nothing");
        let cancel = Stop::default();
        let mut zonos = Zonos::new(program, &mut |_| {}, &cancel).unwrap();
        let button = cancel.clone();
        let started = dir.path().join("starts");
        let click = std::thread::spawn(move || {
            while !started.exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(500));
            button.stop();
            Instant::now()
        });
        let error = zonos
            .say("Kumusta.", &Speaker::Own("Ximena"), 0, &cancel)
            .unwrap_err();
        let waited = click.join().unwrap().elapsed();
        assert_eq!(error.to_string(), "cancelled");
        assert!(waited < Duration::from_secs(2), "Cancel took {waited:?}");
        assert!(zonos.server.is_none());
        assert_eq!(starts(dir.path()).len(), 1);
    }

    #[test]
    fn a_killed_veecut_takes_the_server_with_it() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", WATCH, "sh", "sleep", "300"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none());
        // All that is left of a killed program is its end of the pipe, closed.
        drop(child.stdin.take());
        for _ in 0..100 {
            if child.try_wait().unwrap().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        child.kill().unwrap();
        panic!("it still runs");
    }
}
