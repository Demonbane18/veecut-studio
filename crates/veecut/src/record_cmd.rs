//! `veecut record`: a voice-over from the microphone.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use clap::Args;
use serde_json::json;
use veecut_engine::agent::AGENT_RUN_ENV;
use veecut_engine::project::Project;
use veecut_engine::sound::record::{self, Recording, Take};

use crate::commands::{Ctx, Out, ProjectArg, project_error, refuse_in_agent_run, rel};

#[derive(Args, Default)]
pub struct RecordArgs {
    /// Stop after this many seconds. Without it, press Enter to stop.
    #[arg(long)]
    seconds: Option<f64>,
    /// Where the recording goes on the timeline, in seconds. Default: after the last voice-over.
    #[arg(long)]
    at: Option<f64>,
    /// A microphone by (a part of) its name. Default: the one your system uses.
    #[arg(long, value_name = "NAME")]
    microphone: Option<String>,
    /// List the microphones and record nothing.
    #[arg(long, conflicts_with_all = ["seconds", "at", "microphone"])]
    list: bool,
    #[command(flatten)]
    project: ProjectArg,
}

pub fn list() -> Out {
    let names = record::microphones();
    let text = match names.split_first() {
        None => "There is no microphone.".into(),
        Some((first, others)) => {
            let others = others.iter().map(|name| format!("\n{name}"));
            format!("{first} (used now)") + &others.collect::<String>()
        }
    };
    Out::new(text, json!({ "microphones": names }))
}

impl RecordArgs {
    pub fn only_lists(&self) -> bool {
        self.list
    }
}

impl Ctx {
    /// Counts to three, records, and puts the recording on the voice track as one undo step.
    pub fn record(&self, args: RecordArgs) -> Result<Out> {
        // An agent has no business listening in on the room.
        refuse_in_agent_run("record", std::env::var_os(AGENT_RUN_ENV).as_deref())?;
        // Nor has one that VeeCut did not start: its commands have no terminal.
        ensure!(
            std::io::stdin().is_terminal(),
            "`veecut record` opens your microphone, so it runs only in a terminal, where you see it"
        );
        for (name, value) in [("--seconds", args.seconds), ("--at", args.at)] {
            let ok = |v: f64| v.is_finite() && v >= 0.0;
            ensure!(
                value.is_none_or(ok),
                "{name} is a number of seconds, 0 or more"
            );
        }
        // A project that cannot take the recording is found out before somebody talks.
        let (dir, _) = self.writable_project(&args.project)?;
        let take = capture(
            record::next_file(&dir),
            args.microphone.as_deref(),
            args.seconds,
        )?;
        let place = |project: &mut Project| {
            let clip = record::place(&self.ws, project, &dir, &take, args.at)?;
            let start = project
                .item(&clip)
                .context("it is not on the timeline")?
                .start;
            Ok((clip, start))
        };
        let (clip, start) = self
            .ws
            .edit_project(&dir, place)
            .map_err(project_error)
            .with_context(|| format!("The recording is safe in {}", take.path.display()))?;
        let path = rel(&self.ws, &take.path);
        Ok(Out::new(
            format!(
                "Recorded {:.1} s into {path}. It plays from {start:.1} s ({clip}). Undo with `veecut undo`.",
                take.seconds
            ),
            json!({ "path": path, "seconds": take.seconds, "clip": clip, "start": start }),
        ))
    }
}

/// Records into `file` until `seconds` are over, or Enter or Ctrl-C is pressed.
fn capture(file: PathBuf, microphone: Option<&str>, seconds: Option<f64>) -> Result<Take> {
    let stop = Arc::new(AtomicBool::new(false));
    let pressed = Arc::clone(&stop);
    ctrlc::set_handler(move || pressed.store(true, Relaxed)).context("listening for Ctrl-C")?;
    // It is open while the count runs, so a slow microphone does not swallow the first word.
    let recording = Recording::start(&file, microphone)?;
    recording.pause(true);
    let mut out = std::io::stderr();
    for left in (1..=3).rev() {
        let _ = write!(out, "\r  {left} ");
        let _ = out.flush();
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until && !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    recording.level();
    recording.pause(false);
    if seconds.is_none() {
        let pressed = Arc::clone(&stop);
        std::thread::spawn(move || {
            let _ = std::io::stdin().read_line(&mut String::new());
            pressed.store(true, Relaxed);
        });
    }
    let hint = if seconds.is_none() {
        "  Enter stops"
    } else {
        ""
    };
    let done = |recording: &Recording| {
        stop.load(Relaxed)
            || recording.problem().is_some()
            || seconds.is_some_and(|s| recording.seconds() >= s)
    };
    while !done(&recording) {
        let bars = (recording.level().sqrt() * 20.0).round() as usize;
        let meter = "#".repeat(bars) + &"-".repeat(20 - bars.min(20));
        let _ = write!(out, "\r  {:5.1} s  {meter}{hint}", recording.seconds());
        let _ = out.flush();
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = writeln!(out);
    let problem = recording.problem();
    let take = recording.stop()?;
    if let Some(problem) = problem {
        let _ = writeln!(out, "  {problem}");
    }
    Ok(take)
}
