//! Runs the speech model in a child process. One failed check inside whisper.cpp calls `abort`,
//! which would take an open editor down with it. A child also gives all its memory back.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use super::local::hear;
use crate::generate::Stop;
use crate::transcript::TranscriptWord;

/// The first argument of a child started to run the model.
const ARGUMENT: &str = "__speech-model";

/// This program, once it has called [`serve_speech_model`].
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// One recording to listen to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Job {
    pub media: PathBuf,
    pub model: PathBuf,
    pub model_name: String,
    pub language: Option<String>,
    pub cpu_only: bool,
    /// Take word times from the model's attention. They are the better ones, but working them out
    /// is the step of whisper.cpp that can fail its own check.
    pub align: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Heard {
    pub words: Vec<TranscriptWord>,
    pub language: Option<String>,
    pub duration: f64,
}

/// A line the child prints.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    Progress(String),
    Heard(Heard),
    Failed(String),
}

/// Every VeeCut program calls this first in `main`. In a child started to run the speech model it
/// does that and exits. Anywhere else it lets transcription start such children; a program that
/// never calls it runs the model itself.
pub fn serve_speech_model() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == ARGUMENT) {
        let say = |line: &Line| {
            let mut out = std::io::stdout().lock();
            // Nobody reads it any more when the parent is gone, and then nobody needs the words.
            if serde_json::to_writer(&mut out, line).is_err() || writeln!(out).is_err() {
                std::process::exit(1);
            }
        };
        let job = args.next().unwrap_or_default();
        let heard = serde_json::from_str(&job.to_string_lossy())
            .map_err(anyhow::Error::from)
            .and_then(|job| hear(&job, &mut |text| say(&Line::Progress(text.into()))));
        say(&match heard {
            Ok(heard) => Line::Heard(heard),
            Err(error) => Line::Failed(format!("{error:#}")),
        });
        std::process::exit(0);
    }
    if let Ok(program) = std::env::current_exe() {
        let _ = PROGRAM.set(program);
    }
}

/// Listens to the job's recording, in a child when this program can start one.
pub(super) fn listen(job: Job, cancel: &Stop, progress: &mut dyn FnMut(&str)) -> Result<Heard> {
    let Some(program) = PROGRAM.get() else {
        return hear(&job, progress);
    };
    let start = |job: &Job| {
        let mut command = Command::new(program);
        command.arg(ARGUMENT).arg(serde_json::to_string(job)?);
        Ok(command)
    };
    in_child(&start, job, cancel, progress)
}

/// Runs the job, and again more carefully each time the child dies without an answer.
fn in_child(
    start: &dyn Fn(&Job) -> Result<Command>,
    mut job: Job,
    cancel: &Stop,
    progress: &mut dyn FnMut(&str),
) -> Result<Heard> {
    loop {
        if let Some(heard) = attempt(start(&job)?, cancel, progress)? {
            return Ok(heard);
        }
        if job.align {
            job.align = false;
        } else if !job.cpu_only {
            job.cpu_only = true;
        } else {
            bail!(
                "the speech model stopped unexpectedly on {}. Your project is unchanged",
                job.media.display()
            );
        }
        progress("The speech model stopped unexpectedly; trying again another way");
    }
}

/// One child. `None` when it died without an answer.
fn attempt(
    mut command: Command,
    cancel: &Stop,
    progress: &mut dyn FnMut(&str),
) -> Result<Option<Heard>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("starting the speech model")?;
    let out = child
        .stdout
        .take()
        .context("the speech model's output was not piped")?;
    let (tx, lines) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut answer = Ok(None);
    loop {
        match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => match serde_json::from_str(&line) {
                Ok(Line::Progress(text)) => progress(&text),
                Ok(Line::Heard(heard)) => answer = Ok(Some(heard)),
                Ok(Line::Failed(why)) => answer = Err(anyhow!(why)),
                // Something a library printed.
                Err(_) => {}
            },
            Err(RecvTimeoutError::Timeout) if cancel.is_stopped() => {
                let _ = child.kill();
                answer = Err(anyhow!("Transcription cancelled."));
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = child.wait();
    let _ = reader.join();
    answer
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn job() -> Job {
        Job {
            media: "take.mp4".into(),
            model: "model.bin".into(),
            model_name: "base".into(),
            language: Some("tl".into()),
            cpu_only: false,
            align: true,
        }
    }

    /// Runs `script` as the child; `$1` says how the job asks for it.
    fn run(script: &str, cancel: &Stop) -> (Result<Heard>, Vec<String>) {
        let mut said = Vec::new();
        let start = |job: &Job| {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", script, "child"])
                .arg(format!("align={} cpu={}", job.align, job.cpu_only));
            Ok(command)
        };
        let heard = in_child(&start, job(), cancel, &mut |text| said.push(text.into()));
        (heard, said)
    }

    const ANSWER: &str = r#"echo '{"heard":{"words":[{"text":"Kamusta","start":0.5,"end":0.9}],"language":"tl","duration":2.5}}'"#;

    #[test]
    fn an_answer_and_its_progress_come_back() {
        let script = format!(r#"echo '{{"progress":"Transcribing: 50%"}}'; echo noise; {ANSWER}"#);
        let (heard, said) = run(&script, &Stop::default());
        let heard = heard.unwrap();
        assert_eq!(
            (heard.words[0].text.as_str(), heard.duration),
            ("Kamusta", 2.5)
        );
        assert_eq!(said, ["Transcribing: 50%"]);
    }

    #[test]
    fn a_child_that_aborts_is_run_again_more_carefully() {
        let until = |ok: &str| format!(r#"[ "$1" = "{ok}" ] || kill -ABRT $$; {ANSWER}"#);
        for (ok, tries) in [
            ("align=true cpu=false", 0),
            ("align=false cpu=false", 1),
            ("align=false cpu=true", 2),
        ] {
            let (heard, said) = run(&until(ok), &Stop::default());
            assert_eq!(heard.unwrap().words.len(), 1, "{ok}");
            assert_eq!(said.len(), tries, "{ok}");
        }
        let (heard, _) = run("kill -ABRT $$", &Stop::default());
        let error = heard.unwrap_err().to_string();
        assert!(
            error.contains("stopped unexpectedly on take.mp4"),
            "{error}"
        );
    }

    #[test]
    fn a_reported_failure_is_final_and_cancel_ends_the_child() {
        let (heard, said) = run(
            r#"echo '{"failed":"could not load model.bin"}'"#,
            &Stop::default(),
        );
        assert_eq!(heard.unwrap_err().to_string(), "could not load model.bin");
        assert!(said.is_empty(), "no second try");

        let cancel = Stop::default();
        cancel.stop();
        let began = std::time::Instant::now();
        let (heard, _) = run("exec sleep 30", &cancel);
        assert!(heard.unwrap_err().to_string().contains("cancelled"));
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_job_survives_the_command_line() {
        let text = serde_json::to_string(&job()).unwrap();
        assert_eq!(serde_json::from_str::<Job>(&text).unwrap(), job());
    }
}
