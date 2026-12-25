//! The voices of the person's Higgsfield account. Every reading costs credits, so somebody agrees to
//! the price of a script first, each line is read once, and one that is paid for is fetched again
//! and never paid twice: its job stays in a folder of VeeCut's own, for every workspace.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

use super::text::Line;
use super::voices::{Chosen, Engine};
use super::{Sound, Speak};
use crate::config::{self, Config};
use crate::fsutil::write_atomic;
use crate::generate::{self, Higgsfield, Job, Outcome, Stop, TheirVoice};
use crate::media;
use crate::workspace::Workspace;

/// The one of the makers behind [`generate::VOICE_MODEL`] that reads Filipino.
const MAKER: &str = "elevenlabs";

/// Nobody agreed yet to what a script costs. Travels inside `anyhow::Error`; find it with
/// `error.downcast_ref::<NeedsCredits>()`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NeedsCredits {
    pub voice: String,
    pub credits: f64,
}

impl fmt::Display for NeedsCredits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { voice, credits } = self;
        write!(
            f,
            "{voice} reads this for {credits} Higgsfield credits. Nothing was spent"
        )
    }
}

impl std::error::Error for NeedsCredits {}

pub(super) fn connected() -> bool {
    Config::load().is_ok_and(|config| config.higgsfield.connected)
}

fn list() -> PathBuf {
    config::home().join("higgsfield-voices.json")
}

/// The voices of the account as VeeCut last heard of them. None while Higgsfield is not connected.
pub(super) fn known() -> Vec<TheirVoice> {
    let saved = || serde_json::from_slice(&std::fs::read(list()).ok()?).ok();
    match connected() {
        true => saved().unwrap_or_default(),
        false => Vec::new(),
    }
}

/// "higgsfield:Grady" or "higgsfield/grady".
pub(super) fn is_meant(voice: &str) -> bool {
    let voice = voice.trim().to_lowercase();
    voice.starts_with("higgsfield:") || voice.starts_with("higgsfield/")
}

/// Whether [`refresh_voices`] would ask.
pub fn voices_are_old() -> bool {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    let saved = || list().metadata().ok()?.modified().ok()?.elapsed().ok();
    connected() && saved().is_none_or(|age| age > DAY)
}

/// Asks Higgsfield which voices there are, at most once a day. It is free and can take a minute, so
/// never on a window's own thread. Does nothing while Higgsfield is not connected.
pub fn refresh_voices() -> Result<()> {
    if !voices_are_old() {
        return Ok(());
    }
    let mut voices = program()?.voices()?;
    // Two of one name would share an id.
    let mut names = HashSet::new();
    voices.retain(|voice| !voice.name.trim().is_empty() && names.insert(voice.name.to_lowercase()));
    write_atomic(&list(), &serde_json::to_vec(&voices)?)
}

fn program() -> Result<Higgsfield> {
    Higgsfield::find()
        .context("Higgsfield's program is not on this computer. Connect Higgsfield again.")
}

/// Where its jobs and recordings are. They are not of one workspace, as no spoken line is.
fn room() -> Workspace {
    // ponytail: paid recordings stay, about 1 MB a minute; clean up here if that ever matters.
    Workspace {
        root: config::home().join("higgsfield-voices"),
    }
}

/// Whether `ws` holds voices and is no workspace of a person.
pub(crate) fn is_room(ws: &Path) -> bool {
    ws == room().root
}

/// What makes Higgsfield read a line. It gets numbers as words: "₱1,500" was once read as five
/// thousand five hundred, and without the pesos.
fn job(chosen: &Chosen, line: &Line) -> Job {
    let mut params = BTreeMap::from([("variant".into(), MAKER.into())]);
    if let Some(theirs) = &chosen.theirs {
        params.insert("voice_id".into(), theirs.id.clone());
        params.insert("voice_type".into(), theirs.voice_type.clone());
    }
    Job {
        model: generate::VOICE_MODEL.into(),
        prompt: line.spoken(),
        params,
        ..Job::default()
    }
}

/// What a line is made with, for the cache of spoken lines.
pub(super) fn version(theirs: Option<&TheirVoice>) -> String {
    let id = theirs.map_or("", |theirs| &theirs.id);
    format!("{} {MAKER} {id}", generate::VOICE_MODEL)
}

/// What `jobs` cost, for as long as somebody takes to say yes to it. Each one is priced afresh
/// before it is made, and not made when that changed.
fn prices(program: &Higgsfield, jobs: &[Job]) -> Result<Vec<f64>> {
    static ASKED: Mutex<Vec<(Job, f64, Instant)>> = Mutex::new(Vec::new());
    const FRESH: Duration = Duration::from_secs(120);
    let asked = || ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    asked().retain(|(.., at)| at.elapsed() < FRESH);
    let known = |job: &Job| {
        let asked = asked();
        let same = asked.iter().find(|(known, ..)| known == job);
        same.map(|(_, price, _)| *price)
    };
    let new: Vec<Job> = (jobs.iter().filter(|job| known(job).is_none()))
        .cloned()
        .collect();
    let prices = program.quotes(&new)?;
    let now = Instant::now();
    let fresh = new.into_iter().zip(prices);
    asked().extend(fresh.map(|(job, price)| (job, price, now)));
    jobs.iter()
        .map(|job| known(job).context("Higgsfield did not say what this costs"))
        .collect()
}

/// The job that reads this already, when it is paid for.
fn paid(job: &Job) -> Result<Option<String>> {
    let failed = ["failed", "cancelled", "canceled", "error"];
    let jobs = generate::jobs(&room())?;
    let same = jobs.into_iter().find(|known| {
        known.model == job.model
            && known.prompt == job.prompt
            && known.params == job.params
            && !failed.contains(&known.status.as_str())
    });
    Ok(same.map(|known| known.job_id))
}

/// A reader with the price of each line it may read.
pub(super) struct Reader {
    program: Higgsfield,
    prices: Vec<(Job, f64)>,
}

impl Reader {
    /// Asks the price of the lines that are not paid for, and goes on only when `request` agrees
    /// to it and it is inside the person's limits.
    pub(super) fn open(chosen: &Chosen, lines: &[&Line], request: &Speak) -> Result<Self> {
        let program = program()?;
        let mut jobs: Vec<Job> = Vec::new();
        for line in lines {
            let job = job(chosen, line);
            // The same words twice are read once.
            if !jobs.contains(&job) && paid(&job)?.is_none() {
                jobs.push(job);
            }
        }
        let prices = prices(&program, &jobs)?;
        // Tenths of a credit do not add up to a round number.
        let total = (prices.iter().sum::<f64>() * 100.0).round() / 100.0;
        generate::allow_batch(&prices, total, &Config::load()?.higgsfield_limits())?;
        if total > 0.0 {
            let credits = NeedsCredits {
                voice: chosen.voice.name.clone(),
                credits: total,
            };
            match request.credits {
                None => return Err(credits.into()),
                Some(agreed) => ensure!(
                    (agreed - total).abs() <= 0.01 + f64::EPSILON,
                    "The price changed to {total} credits (you agreed to {agreed}). Nothing was spent. Check the price again."
                ),
            }
        }
        Ok(Self {
            program,
            prices: jobs.into_iter().zip(prices).collect(),
        })
    }

    pub(super) fn say(&self, chosen: &Chosen, line: &Line, stop: &Stop) -> Result<Sound> {
        const PATIENCE: Duration = Duration::from_secs(300);
        const RATE: u32 = 44_100;
        let (room, job) = (room(), job(chosen, line));
        let quiet = &mut |_: &str| {};
        let outcome = match paid(&job)? {
            Some(id) => generate::resume(&room, &self.program, &id, PATIENCE, stop, quiet)?,
            None => {
                let price = self.prices.iter().find(|(known, _)| *known == job);
                let price = price.context("nobody agreed to the price of this line")?.1;
                let limits = Config::load()?.higgsfield_limits();
                generate::generate(
                    &room,
                    &self.program,
                    &job,
                    price,
                    &limits,
                    PATIENCE,
                    stop,
                    quiet,
                )?
            }
        };
        match outcome {
            Outcome::Done(made) => Ok(Sound {
                samples: media::pcm_mono(&made.path, RATE, None)?,
                rate: RATE,
            }),
            Outcome::Running { .. } if stop.is_stopped() => bail!("cancelled"),
            Outcome::Running { .. } => bail!(
                "Higgsfield is still reading this. It is paid for: ask for the same words again in a minute, and it costs nothing more."
            ),
        }
    }
}

/// What it costs to have `request` read, in Higgsfield credits. `None` when it costs none: a voice
/// that is no voice of Higgsfield, or words that it read before. Nothing is spent, but Higgsfield
/// gets the script to say its price.
pub fn price(request: &Speak, cancel: &Stop) -> Result<Option<f64>> {
    let ask = Speak {
        credits: None,
        ..request.clone()
    };
    if ask.chosen()?.0.voice.engine != Engine::Higgsfield {
        return Ok(None);
    }
    match super::speak(&ask, &mut |_| {}, cancel) {
        Ok(_) => Ok(None),
        Err(error) => match error.downcast::<NeedsCredits>() {
            Ok(needs) => Ok(Some(needs.credits)),
            Err(error) => Err(error),
        },
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::agent::AGENT_RUN_ENV;
    use crate::project::Source;
    use crate::speak::{self, State, Voice};

    /// Higgsfield's program without Higgsfield: its price is 0.15 for every 50 letters, as it was
    /// on 2026-12-25, and a job never ends by itself.
    const FAKE: &str = r##"#!/bin/sh
here="${0%/*}"
echo "$1 $2" >> "$here/calls"
case "$1 $2" in
  'voices list') echo '{"items":[{"id":"v-1","name":"Grady","voice_type":"preset"},{"id":"v-2","name":"Harper","voice_type":"preset"}],"cursor":null}' ;;
  'model get') echo '{"display_name":"Text to Speech V2","type":"audio","params":[{"name":"prompt","type":"string","required":true},{"name":"variant","type":"string","required":true,"enum":["elevenlabs"]},{"name":"voice_id","type":"string","required":true},{"name":"voice_type","type":"string","required":true,"enum":["preset","element"]}]}' ;;
  'generate cost') awk -v n="${#5}" 'BEGIN { printf "{\"credits\":%.2f}\n", 0.15 * int((n + 49) / 50) }' ;;
  'generate create')
    echo "$*" >> "$here/created"
    echo "[\"job-$(($(wc -l < "$here/created")))\"]" ;;
  'generate wait') if test -f "$here/fails"; then echo '{"status":"failed"}'; else echo '{"status":"running"}'; fi ;;
  *) echo 'Error: unexpected' >&2; exit 1 ;;
esac
"##;

    const LINE: &str = "Kumusta kayong lahat, ₱500 lang ang bago kong laro ngayong araw.";

    fn child(case: &str, agent: bool, config: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let program = tmp.path().join("higgsfield");
        fs::write(&program, FAKE).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let home = tmp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(home.join("config.toml"), config).unwrap();
        let mut test = std::process::Command::new(std::env::current_exe().unwrap());
        test.args(["--exact", "speak::higgsfield::tests::with_the_stand_in"])
            .env("VEECUT_TEST_VOICES", case)
            .env("VEECUT_HOME", &home)
            .env("VEECUT_HIGGSFIELD", &program)
            .env_remove(AGENT_RUN_ENV);
        if agent {
            test.env(AGENT_RUN_ENV, "1");
        }
        let out = test.output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        let ran = out.status.success() && said.contains("1 passed");
        assert!(
            ran,
            "{case}: {said}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn a_paid_voice_reads_only_after_a_yes_and_never_twice_for_the_same_words() {
        child("person", false, "[higgsfield]\nconnected = true\n");
    }

    #[test]
    fn a_job_that_failed_is_no_reading_and_has_a_price_again() {
        child("failed", false, "[higgsfield]\nconnected = true\n");
    }

    #[test]
    fn limits_and_a_changed_price_stop_a_voice_before_it_spends() {
        let limit = "[higgsfield]\nconnected = true\nmax_credits_per_job = 0.2\n";
        child("limits", false, limit);
        let day = "[higgsfield]\nconnected = true\nmax_credits_per_day = 0.2\n";
        child("limits", false, day);
        child("price", false, "[higgsfield]\nconnected = true\n");
    }

    #[test]
    fn an_agent_learns_the_price_and_spends_only_when_the_person_lets_it() {
        child("agent", true, "[higgsfield]\nconnected = true\n");
        let may = "[higgsfield]\nconnected = true\nagents_may_spend = true\n";
        child("agent-may", true, may);
    }

    #[test]
    fn nothing_is_asked_of_higgsfield_before_it_is_connected() {
        child("apart", false, "");
    }

    #[test]
    fn with_the_stand_in() {
        let Ok(case) = std::env::var("VEECUT_TEST_VOICES") else {
            return;
        };
        let home = config::home();
        let lines = |file: &str| {
            let text = fs::read_to_string(home.with_file_name(file)).unwrap_or_default();
            text.lines().map(str::to_owned).collect::<Vec<_>>()
        };
        let created = || lines("created").len();
        let stop = Stop::default();
        let request = |credits| Speak {
            voice: Some("higgsfield:Grady".into()),
            credits,
            ..Speak::new(LINE)
        };
        let speak = |credits| speak::speak(&request(credits), &mut |_| {}, &stop);
        let error = |credits| speak(credits).map(|_| ()).unwrap_err();
        let of = |voices: &[Voice], name: &str| -> Vec<Engine> {
            let named = voices.iter().filter(|voice| voice.name == name);
            named.map(|voice| voice.engine).collect()
        };
        let price = 0.3;
        match case.as_str() {
            "apart" => {
                assert!(!voices_are_old());
                refresh_voices().unwrap();
                assert!(of(&speak::voices(), "Grady").is_empty());
                assert!(error(Some(price)).to_string().contains("not connected"));
                assert_eq!(lines("calls"), [""; 0]);
            }
            "agent" => {
                let needs = error(None);
                assert_eq!(needs.downcast_ref::<NeedsCredits>().unwrap().credits, price);
                let refused = error(Some(price)).to_string();
                assert!(refused.contains("agents_may_spend = true"), "{refused}");
                assert_eq!(created(), 0);
            }
            "agent-may" => {
                assert!(error(Some(price)).to_string().contains("still reading"));
                assert_eq!(created(), 1);
            }
            "limits" => {
                for credits in [None, Some(price)] {
                    let refused = error(credits).to_string();
                    assert!(refused.contains("max_credits_per_"), "{refused}");
                }
                assert_eq!(created(), 0);
            }
            "price" => {
                let changed = error(Some(0.15)).to_string();
                assert!(changed.contains("price changed to 0.3"), "{changed}");
                assert_eq!(created(), 0);
            }
            "failed" => {
                fs::write(home.with_file_name("fails"), "").unwrap();
                assert!(error(Some(price)).to_string().contains("failed"));
                assert_eq!(created(), 1);
                // It is no recording, so another one needs another yes.
                assert_eq!(speak::price(&request(None), &stop).unwrap(), Some(price));
                assert!(error(None).is::<NeedsCredits>());
                assert_eq!(created(), 1);
            }
            "person" => {
                // The list comes with the first use of a name, and the free Harper stays first.
                assert_eq!(speak::price(&request(None), &stop).unwrap(), Some(price));
                let voices = speak::voices();
                assert_eq!(of(&voices, "Grady"), [Engine::Higgsfield]);
                assert_eq!(of(&voices, "Harper"), [Engine::Phonon, Engine::Higgsfield]);
                assert_eq!(speak::find_voice("harper").unwrap().engine, Engine::Phonon);
                let grady = speak::find_voice("higgsfield/grady").unwrap();
                assert!(grady.state == State::Ready && grady.sample().is_none());
                assert!(grady.languages.contains(&"Filipino"));
                let free = Speak::new("Hello there, this is free.");
                assert_eq!(speak::price(&free, &stop).unwrap(), None);
                assert!(error(None).is::<NeedsCredits>());
                assert_eq!(created(), 0, "a price is no yes");

                // VeeCut ends while Higgsfield reads. The next try goes on with the same job.
                assert!(error(Some(price)).to_string().contains("still reading"));
                for credits in [None, Some(price)] {
                    assert!(error(credits).to_string().contains("still reading"));
                }
                assert_eq!(created(), 1);
                assert_eq!(generate::spent_today(&home), price);
                let sent = &lines("created")[0];
                assert!(sent.contains("--voice-id v-1 --voice-type preset"));
                assert!(sent.contains("limang daang piso lang"), "{sent}");

                finish("job-1", 5.0);
                let spoken = speak(None).unwrap();
                let words: Vec<&str> = (spoken.transcript.words.iter())
                    .map(|word| word.text.as_str())
                    .collect();
                assert_eq!(words.join(" "), LINE);
                assert!((spoken.seconds - 5.0).abs() < 0.6, "{}", spoken.seconds);
                assert_eq!(speak::price(&request(None), &stop).unwrap(), None);
                assert_eq!(created(), 1);

                // Where it came from goes with it.
                let ws = Workspace::init(&home.join("videos")).unwrap();
                let file = speak::save_footage(&ws, &spoken).unwrap();
                let source = crate::footage::source_for(&file).unwrap().unwrap();
                assert_eq!(source.provider, "higgsfield");
                assert!(source.credit.unwrap().contains("AI-generated"));

                // Only the new paragraph costs something.
                let longer = Speak {
                    text: format!("{LINE}\n\nSalamat po."),
                    ..request(None)
                };
                assert_eq!(speak::price(&longer, &stop).unwrap(), Some(0.15));
            }
            other => panic!("no case {other}"),
        }
    }

    /// What a finished job leaves: a recording with its source, and its place in the history.
    fn finish(id: &str, seconds: f64) {
        let room = room();
        fs::create_dir_all(room.footage()).unwrap();
        let file = room.footage().join(format!("higgsfield-{id}.wav"));
        let samples = (0..(seconds * 16_000.0) as usize).map(|i| (i as f32 * 0.2).sin() * 0.3);
        let sound = Sound {
            samples: samples.collect(),
            rate: 16_000,
        };
        super::super::write_wav(&file, &sound).unwrap();
        let source = serde_json::to_vec(&Source::default()).unwrap();
        fs::write(crate::footage::sidecar_path(&file), source).unwrap();
        let history = room.root.join(".veecut/higgsfield-jobs.json");
        let mut jobs = generate::jobs(&room).unwrap();
        let job = jobs.iter_mut().find(|job| job.job_id == id).unwrap();
        job.path = Some(file);
        job.status = "completed".into();
        fs::write(history, serde_json::to_vec(&jobs).unwrap()).unwrap();
    }
}
