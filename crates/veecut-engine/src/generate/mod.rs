//! Higgsfield's official CLI owns sign-in. VeeCut passes argv, never tokens or a shell.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config;
use crate::footage::{self, MediaKind};
use crate::fsutil;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Canvas, Project, Source};
use crate::recipes;
use crate::speak;
use crate::workspace::Workspace;

mod pictures;
pub use pictures::{
    DEFAULT_PICTURE_STYLE, Picture, PictureLine, PictureQuote, Pictures, picture_estimate,
    picture_sentences, pictures_for_lines, pictures_for_lines_until,
};

/// The CLI's own account and workspace calls can take over 15 seconds.
const CHECK_TIMEOUT: Duration = Duration::from_secs(40);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
/// Higgsfield answers a free question in one to four seconds. After that, `ask` tries once more.
const AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 4 });
const TRIES: u32 = 6;
const LEDGER: &str = "higgsfield-spend.jsonl";
const JOBS: &str = "higgsfield-jobs.json";
/// By then a job that was made is in Higgsfield's list.
const SURE_AFTER: chrono::Duration = chrono::Duration::minutes(2);
const UNSURE: &str = "Higgsfield did not say whether it took the last job. Try again in two minutes: its list shows it by then, and nothing is paid twice. `veecut generate jobs --reconcile` lets you look yourself.";
const RECOVERY_CHANGED: &str = "The pending Higgsfield creation changed or was resolved; run `veecut generate jobs --reconcile` again for a fresh confirmation.";
pub(crate) const LICENSE: &str = "Made with Higgsfield under your plan";
pub const IMAGE_MODEL: &str = "gpt_image_2_6";
pub const VIDEO_MODEL: &str = "seedance_2_5";
pub const SONG_MODEL: &str = "elevenlabs_music_v2_5";
/// The shortest and the longest song it makes.
pub const SONG_SECONDS: (f64, f64) = (3.0, 600.0);
pub const SOUND_MODEL: &str = "mirelo_text_to_sfx_2";
/// Reads words out loud. What it costs goes by the letter.
pub const VOICE_MODEL: &str = "text2speech_v2";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    Video,
    Image,
    Song,
    /// A sound effect.
    Sound,
    Voice,
}

impl Media {
    /// What a model makes. Higgsfield calls songs, sounds and voices all "audio", so the model's
    /// name tells them apart.
    fn of(kind: &str, model: &str) -> Option<Self> {
        Some(match kind {
            "video" => Self::Video,
            "image" => Self::Image,
            "audio" if model.contains("music") => Self::Song,
            "audio" if model.contains("sfx") => Self::Sound,
            "audio" => Self::Voice,
            _ => return None,
        })
    }

    /// Higgsfield's word for it.
    fn kind(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Image => "image",
            Self::Song | Self::Sound | Self::Voice => "audio",
        }
    }

    /// The model VeeCut uses when nobody chose one.
    pub fn usual_model(self) -> &'static str {
        match self {
            Self::Video => VIDEO_MODEL,
            Self::Image => IMAGE_MODEL,
            Self::Song => SONG_MODEL,
            Self::Sound => SOUND_MODEL,
            Self::Voice => VOICE_MODEL,
        }
    }

    /// Something to hear, not to see.
    pub fn is_heard(self) -> bool {
        self.kind() == "audio"
    }

    fn role(self) -> AssetRole {
        match self {
            Self::Video | Self::Image => AssetRole::Broll,
            Self::Song => AssetRole::Music,
            Self::Sound => AssetRole::Sfx,
            Self::Voice => AssetRole::Voice,
        }
    }
}

impl From<Media> for MediaKind {
    fn from(value: Media) -> Self {
        match value {
            Media::Video => Self::Video,
            Media::Image => Self::Image,
            Media::Song => Self::Music,
            Media::Sound | Media::Voice => Self::Sound,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Readiness {
    Ready { plan: String, credits: f64 },
    NotInstalled,
    SignedOut,
    NoWorkspace,
    CheckFailed(String),
}

impl Serialize for Readiness {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let value = match self {
            Self::Ready { plan, credits } => {
                serde_json::json!({"status":"ready", "plan":plan, "credits":credits})
            }
            Self::NotInstalled => serde_json::json!({"status":"not_installed"}),
            Self::SignedOut => serde_json::json!({"status":"signed_out"}),
            Self::NoWorkspace => serde_json::json!({"status":"no_workspace"}),
            Self::CheckFailed(message) => {
                serde_json::json!({"status":"check_failed", "message":message})
            }
        };
        value.serialize(serializer)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    #[serde(rename = "type", alias = "kind")]
    pub kind: String,
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub required: bool,
    #[serde(default, rename = "enum", alias = "choices")]
    pub choices: Vec<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub model: String,
    pub prompt: String,
    pub start_image: Option<PathBuf>,
    pub params: BTreeMap<String, String>,
    /// Originating project folder, for surfaces to import a resumed result into the same edit.
    pub project: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub per_job: f64,
    pub per_day: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Done(Generated),
    Running { job_id: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Generated {
    pub path: PathBuf,
    pub job_id: String,
    pub credits: f64,
    pub media: Media,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobRecord {
    pub job_id: String,
    pub model: String,
    pub prompt: String,
    pub params: BTreeMap<String, String>,
    pub credits: f64,
    pub created_at: String,
    pub project: Option<String>,
    pub status: String,
    pub path: Option<PathBuf>,
    pub media: Media,
    pub display_name: String,
}

/// Stops local waiting only. The paid server job remains in history and can be resumed.
#[derive(Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Work that is stopped by a flag of its own.
impl From<Arc<AtomicBool>> for Stop {
    fn from(flag: Arc<AtomicBool>) -> Self {
        Self(flag)
    }
}

#[derive(Clone, Debug)]
pub struct Higgsfield {
    program: PathBuf,
    npm: bool,
    blocked_shim: bool,
}

#[derive(Clone)]
struct ModelInfo {
    display_name: String,
    media: Media,
    params: Vec<Param>,
}

/// A voice of the person's Higgsfield account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TheirVoice {
    pub id: String,
    pub name: String,
    /// `preset` for one that everybody has, `element` for a copied one.
    pub voice_type: String,
}

impl Higgsfield {
    pub fn find() -> Option<Self> {
        if let Some(path) = std::env::var_os("VEECUT_HIGGSFIELD") {
            return Self::resolve(Path::new(&path));
        }
        Self::resolve(&crate::agent::find_program("higgsfield")?)
    }

    fn resolve(path: &Path) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        let real = fs::canonicalize(path).ok()?;
        let binary = if cfg!(windows) { "hf.exe" } else { "hf" };
        if real.ends_with(Path::new("@higgsfield/cli/bin/higgsfield.js")) {
            let vendor = real.parent()?.parent()?.join("vendor").join(binary);
            return Some(Self {
                blocked_shim: !vendor.is_file(),
                program: vendor,
                npm: true,
            });
        }
        let shim = real.extension().is_some_and(|e| {
            e.eq_ignore_ascii_case("cmd")
                || e.eq_ignore_ascii_case("bat")
                || e.eq_ignore_ascii_case("ps1")
        });
        let windows_vendor = real
            .parent()?
            .join("node_modules/@higgsfield/cli/vendor/hf.exe");
        if shim || (real.file_name() == Some(OsStr::new("higgsfield")) && windows_vendor.is_file())
        {
            return Some(Self {
                blocked_shim: !windows_vendor.is_file(),
                program: windows_vendor,
                npm: true,
            });
        }
        Some(Self {
            program: real,
            npm: false,
            blocked_shim: false,
        })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        for (key, _) in std::env::vars_os() {
            if private_env(&key) {
                command.env_remove(key);
            }
        }
        if self.npm {
            command.env("HIGGSFIELD_INSTALL_METHOD", "npm");
        }
        command
    }

    pub fn login(&self) -> Command {
        let mut command = self.command();
        command.args(["auth", "login"]);
        command
    }

    pub fn logout(&self) -> Result<()> {
        self.change(&["auth", "logout"])
    }

    pub fn status(&self) -> Readiness {
        let result = self.ask(&args(&["account", "status", "--json"]), CHECK_TIMEOUT, None);
        match result {
            Ok(Some(output)) if output.status.code() == Some(2) => Readiness::SignedOut,
            Ok(Some(output)) if output.status.code() == Some(4) => Readiness::NoWorkspace,
            Ok(Some(output)) if output.status.success() => {
                #[derive(Deserialize)]
                struct Account {
                    credits: f64,
                    subscription_plan_type: String,
                }
                match serde_json::from_slice::<Account>(&output.stdout) {
                    Ok(a) if a.credits.is_finite() && a.credits >= 0.0 => Readiness::Ready {
                        plan: a.subscription_plan_type,
                        credits: a.credits,
                    },
                    _ => Readiness::CheckFailed(
                        "Higgsfield sent an unreadable account status; check again.".into(),
                    ),
                }
            }
            Ok(Some(output)) => {
                Readiness::CheckFailed(safe_error(&String::from_utf8_lossy(&output.stderr)))
            }
            Ok(None) => Readiness::CheckFailed(format!(
                "Higgsfield did not answer within {} seconds; check again.",
                CHECK_TIMEOUT.as_secs()
            )),
            Err(_) if !self.program.is_file() && !self.blocked_shim => Readiness::NotInstalled,
            Err(e) => Readiness::CheckFailed(e.to_string()),
        }
    }

    pub fn workspaces(&self) -> Result<Vec<(String, String)>> {
        #[derive(Deserialize)]
        struct BillingWorkspace {
            id: String,
            name: String,
        }
        let value = self.json(&["workspace", "list"], CHECK_TIMEOUT)?;
        let rows: Vec<BillingWorkspace> = serde_json::from_value(value)
            .context("Higgsfield sent an unreadable workspace list")?;
        Ok(rows.into_iter().map(|row| (row.id, row.name)).collect())
    }

    pub fn set_workspace(&self, id: &str) -> Result<()> {
        identifier(id, "workspace id")?;
        self.change(&["workspace", "set", id])
    }

    fn change(&self, argv: &[&str]) -> Result<()> {
        let mut argv = args(argv);
        argv.push("--json".into());
        let output = self
            .run(&argv, CHECK_TIMEOUT, None)?
            .context("Higgsfield did not answer in time; check the connection again")?;
        ensure!(
            output.status.success(),
            "{}",
            safe_error(&String::from_utf8_lossy(&output.stderr))
        );
        Ok(())
    }

    pub fn models(&self, media: Media) -> Result<Vec<Model>> {
        let listed = self.listed_with(media)?.into_iter();
        Ok(listed
            .filter(|(made, _)| *made == media)
            .map(|(_, model)| model)
            .collect())
    }

    /// The models of the list that `media` is in, with what each makes. Higgsfield has one list for
    /// everything that is heard.
    pub fn listed_with(&self, media: Media) -> Result<Vec<(Media, Model)>> {
        #[derive(Deserialize)]
        struct Entry {
            #[serde(alias = "job_set_type")]
            job_type: String,
            #[serde(alias = "name")]
            display_name: String,
        }
        let kind = format!("--{}", media.kind());
        let value = self.json(&["model", "list", &kind], REQUEST_TIMEOUT)?;
        let rows: Vec<Entry> =
            serde_json::from_value(value).context("Higgsfield sent an unreadable model list")?;
        Ok(rows
            .into_iter()
            .filter_map(|m| {
                let made = Media::of(media.kind(), &m.job_type)?;
                let (id, name) = (m.job_type, m.display_name);
                Some((made, Model { id, name }))
            })
            .collect())
    }

    /// What the model with this id makes. `None` when Higgsfield has no such model.
    pub fn media_of(&self, model: &str) -> Result<Option<Media>> {
        for list in [Media::Video, Media::Image, Media::Song] {
            let listed = self.listed_with(list)?;
            if let Some((made, _)) = listed.into_iter().find(|(_, known)| known.id == model) {
                return Ok(Some(made));
            }
        }
        Ok(None)
    }

    /// Every voice of the account. Asking is free.
    pub fn voices(&self) -> Result<Vec<TheirVoice>> {
        #[derive(Deserialize)]
        struct Page {
            items: Vec<TheirVoice>,
            #[serde(default)]
            cursor: Option<String>,
        }
        let mut all = Vec::new();
        let mut cursor = String::new();
        // More than anybody has. A cursor that never ends must not keep it asking.
        for _ in 0..20 {
            let mut argv = vec!["voices", "list", "--size", "100"];
            if !cursor.is_empty() {
                argv.extend(["--cursor", &cursor]);
            }
            let page: Page = serde_json::from_value(self.json(&argv, REQUEST_TIMEOUT)?)
                .context("Higgsfield sent an unreadable list of voices")?;
            all.extend(page.items);
            match page.cursor.filter(|next| !next.is_empty()) {
                Some(next) => cursor = next,
                None => break,
            }
        }
        Ok(all)
    }

    pub fn params(&self, model: &str) -> Result<Vec<Param>> {
        Ok(self.model(model)?.params)
    }

    fn model(&self, model: &str) -> Result<ModelInfo> {
        #[derive(Deserialize)]
        struct Described {
            display_name: String,
            #[serde(rename = "type")]
            kind: String,
            params: Vec<Param>,
        }
        /// A voice-over asks for the same one several times, and what a model takes stays the same.
        static KNOWN: Mutex<Vec<(PathBuf, String, Instant, ModelInfo)>> = Mutex::new(Vec::new());
        const FRESH: Duration = Duration::from_secs(600);
        identifier(model, "model")?;
        let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let this = |(program, id, at, _): &(PathBuf, String, Instant, ModelInfo)| {
            *program == self.program && id == model && at.elapsed() < FRESH
        };
        if let Some((.., info)) = known().iter().find(|entry| this(entry)) {
            return Ok(info.clone());
        }
        let about: Described =
            serde_json::from_value(self.json(&["model", "get", model], REQUEST_TIMEOUT)?)
                .context("Higgsfield sent an unreadable model description")?;
        let info = ModelInfo {
            media: Media::of(&about.kind, model)
                .with_context(|| format!("VeeCut cannot use what {model} makes"))?,
            display_name: about.display_name,
            params: about.params,
        };
        let entry = (
            self.program.clone(),
            model.to_owned(),
            Instant::now(),
            info.clone(),
        );
        let mut known = known();
        known.retain(|(program, id, ..)| *program != self.program || id != model);
        known.push(entry);
        Ok(info)
    }

    pub fn quote(&self, job: &Job) -> Result<f64> {
        let schema = self.model(&job.model)?;
        self.quote_with(job, &schema)
    }

    /// The price of each of several jobs of one model, asked at the same time.
    pub(crate) fn quotes(&self, jobs: &[Job]) -> Result<Vec<f64>> {
        let Some(first) = jobs.first() else {
            return Ok(Vec::new());
        };
        let schema = &self.model(&first.model)?;
        let mut prices = Vec::with_capacity(jobs.len());
        for some in jobs.chunks(6) {
            let asked: Vec<Result<f64>> = thread::scope(|scope| {
                let ask = |job| scope.spawn(move || self.quote_with(job, schema));
                let asked: Vec<_> = some.iter().map(ask).collect();
                let answer = |asked: thread::ScopedJoinHandle<'_, _>| {
                    asked
                        .join()
                        .unwrap_or_else(|_| Err(anyhow!("Higgsfield price check failed")))
                };
                asked.into_iter().map(answer).collect()
            });
            for price in asked {
                prices.push(price?);
            }
        }
        Ok(prices)
    }

    fn quote_with(&self, job: &Job, schema: &ModelInfo) -> Result<f64> {
        let command = job_args("cost", job, &schema.params)?;
        // A start image is uploaded for its price, so that request is sent once.
        let output = if job.start_image.is_some() {
            self.run(&command, REQUEST_TIMEOUT, None)
        } else {
            self.ask(&command, REQUEST_TIMEOUT, None)
        }?
        .context("Higgsfield price check timed out; no job was created")?;
        let value = decode(output)?;
        let credits = value
            .get("credits")
            .and_then(Value::as_f64)
            .context("Higgsfield did not quote credits; VeeCut cannot create an unpriced job")?;
        ensure!(
            credits.is_finite() && credits >= 0.0,
            "Higgsfield sent an invalid credit quote"
        );
        Ok(credits)
    }

    fn json(&self, argv: &[&str], timeout: Duration) -> Result<Value> {
        let mut argv = args(argv);
        argv.push("--json".into());
        decode(
            self.ask(&argv, timeout, None)?
                .context("Higgsfield did not answer in time")?,
        )
    }

    /// Asks something free. Some routes lose part of the new connections and the CLI waits 30
    /// seconds on a lost one, so a silent try gets another beside it and the first answer counts.
    /// No try is cut short, because the CLI may be renewing its sign-in. An answer that says only
    /// that Higgsfield failed is asked for twice more. Never use this for a request that spends
    /// credits, uploads or changes the account.
    fn ask(
        &self,
        argv: &[OsString],
        timeout: Duration,
        stop: Option<&Stop>,
    ) -> Result<Option<Output>> {
        let (tx, rx) = mpsc::channel();
        let start = Instant::now();
        let mut latest = start;
        let (mut begun, mut ended, mut unheard) = (0, 0, None);
        let mut failed = 0;
        while ended < TRIES && start.elapsed() < timeout && !stop.is_some_and(Stop::is_stopped) {
            if begun < TRIES && (begun == ended || latest.elapsed() >= AGAIN) {
                begun += 1;
                latest = Instant::now();
                let (hf, argv, tx) = (self.clone(), argv.to_vec(), tx.clone());
                thread::spawn(move || tx.send(hf.run(&argv, timeout, None)));
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(Ok(Some(output))) if lost(&output) || stumbled(&output) && failed < 2 => {
                    ended += 1;
                    failed += u32::from(stumbled(&output));
                    unheard = Some(output);
                }
                Ok(Ok(None)) => ended += 1,
                Ok(answer) => return answer,
                Err(_) => {}
            }
        }
        Ok(unheard)
    }

    fn run(
        &self,
        argv: &[OsString],
        timeout: Duration,
        stop: Option<&Stop>,
    ) -> Result<Option<Output>> {
        ensure!(
            !self.blocked_shim,
            "Higgsfield's npm launcher has no native vendor binary. Reinstall @higgsfield/cli or set VEECUT_HIGGSFIELD to the native executable; VeeCut will not run cmd.exe."
        );
        if timeout.is_zero() || stop.is_some_and(Stop::is_stopped) {
            return Ok(None);
        }
        let mut child = self
            .command()
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start the Higgsfield CLI; check its installation")?;
        let stdout = child
            .stdout
            .take()
            .context("Higgsfield stdout is unavailable")?;
        let stderr = child
            .stderr
            .take()
            .context("Higgsfield stderr is unavailable")?;
        let out = thread::spawn(move || capture(stdout));
        let err = thread::spawn(move || capture(stderr));
        let start = Instant::now();
        let mut stopped = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error).context("could not wait for Higgsfield");
                }
            }
            if start.elapsed() >= timeout || stop.is_some_and(Stop::is_stopped) {
                stopped = true;
                let _ = child.kill();
                break child
                    .wait()
                    .context("could not stop waiting for Higgsfield")?;
            }
            thread::sleep(Duration::from_millis(25));
        };
        let stdout = out
            .join()
            .map_err(|_| anyhow!("Higgsfield output reader failed"))??;
        let stderr = err
            .join()
            .map_err(|_| anyhow!("Higgsfield error reader failed"))??;
        Ok((!stopped).then_some(Output {
            status,
            stdout,
            stderr,
        }))
    }
}

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn private_env(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    !name.starts_with("HIGGSFIELD_")
        && ["_API_KEY", "_TOKEN", "_SECRET", "_PASSWORD"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

fn capture(mut reader: impl Read) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut bytes = [0; 8192];
    loop {
        let n = reader.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        if output.len() < 4 * 1024 * 1024 {
            output.extend_from_slice(&bytes[..n]);
        }
    }
    Ok(output)
}

/// The official CLI's words for a request that never reached Higgsfield.
fn unreachable(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "no response received",
        "enotfound",
        "econnrefused",
        "econnreset",
        "etimedout",
        "eai_again",
        "getaddrinfo",
        "fetch failed",
        "network error",
        "socket hang up",
        "connection refused",
        "dns error",
        "could not resolve host",
    ]
    .iter()
    .any(|words| lower.contains(words))
}

fn error_line(stderr: &str) -> Option<&str> {
    stderr
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Error:") || line.starts_with("error:"))
}

/// The request never reached Higgsfield, or its answer never came back.
fn lost(output: &Output) -> bool {
    !output.status.success()
        && error_line(&String::from_utf8_lossy(&output.stderr)).is_some_and(unreachable)
}

/// Higgsfield failed without saying why. The same question mostly gets its answer a moment later.
fn stumbled(output: &Output) -> bool {
    !output.status.success()
        && error_line(&String::from_utf8_lossy(&output.stderr)).is_some_and(says_nothing)
}

fn says_nothing(line: &str) -> bool {
    line.ends_with("Higgsfield API request failed.")
}

/// Only the error line and hint reach the UI. Account JSON and sensitive lines never do.
pub fn safe_error(stderr: &str) -> String {
    static EMAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"[^\s<>\"']+@[^\s<>\"']+"#).unwrap());
    let clean = |line: &str| {
        let lower = line.to_ascii_lowercase();
        if [
            "token",
            "secret",
            "password",
            "authorization",
            "bearer",
            "api_key",
            "email",
            "eyj",
        ]
        .iter()
        .any(|word| lower.contains(word))
            || line.contains('{')
        {
            return "Higgsfield could not complete this request (private details omitted)."
                .to_string();
        }
        EMAIL
            .replace_all(line, "[private]")
            .chars()
            .filter(|c| !c.is_control())
            .take(400)
            .collect()
    };
    let hint = stderr
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Hint:"));
    let mut message = match error_line(stderr) {
        Some(line) if unreachable(line) => format!(
            "Could not reach Higgsfield: {}. Check your internet connection, then check again. If other websites open, try another network.",
            clean(
                line.split_once(':')
                    .map_or(line, |(_, detail)| detail)
                    .trim()
                    .trim_end_matches('.')
            )
        ),
        Some(line) if says_nothing(line) => {
            "Higgsfield failed without a reason. Try again in two minutes.".into()
        }
        Some(line) => clean(line),
        None => "Higgsfield could not complete this request; check again.".into(),
    };
    if let Some(hint) = hint {
        message.push('\n');
        message.push_str(&clean(hint));
    }
    message
}

fn decode(output: Output) -> Result<Value> {
    ensure!(
        output.status.success(),
        "{}",
        safe_error(&String::from_utf8_lossy(&output.stderr))
    );
    if output.stdout.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&output.stdout).context("Higgsfield sent an unreadable response")
}

fn identifier(value: &str, what: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 100
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            && !value.starts_with('-'),
        "invalid Higgsfield {what}"
    );
    Ok(())
}

/// One normalization path for Studio, CLI and MCP. A start image is uploaded even for a quote.
pub fn prepare_job(
    hf: &Higgsfield,
    media: Media,
    model: Option<&str>,
    prompt: &str,
    start_image: Option<PathBuf>,
    mut params: BTreeMap<String, String>,
    canvas: Option<&Canvas>,
) -> Result<Job> {
    let selected = model.unwrap_or(media.usual_model());
    let models = hf.models(media)?;
    ensure!(
        models.iter().any(|m| m.id == selected),
        "Higgsfield model {selected} is not available. Current models: {}",
        models
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let schema = hf.model(selected)?;
    ensure!(
        schema.media == media,
        "Higgsfield model does not generate the selected media kind"
    );
    if selected == VIDEO_MODEL {
        for (key, value) in [("draft", "true"), ("duration", "5"), ("resolution", "720p")] {
            params.entry(key.into()).or_insert_with(|| value.into());
        }
        if start_image.is_some() {
            params
                .entry("mode".into())
                .or_insert_with(|| "omni_reference".into());
        }
    }
    let takes = |name: &str| schema.params.iter().any(|param| param.name == name);
    if media.is_heard() && takes("duration") {
        let usual = if media == Media::Song { "30" } else { "3" };
        params
            .entry("duration".into())
            .or_insert_with(|| usual.into());
    }
    // Music under a video has no words of its own unless somebody asks for them.
    if takes("force_instrumental") && !params.contains_key("lyrics") {
        params
            .entry("force_instrumental".into())
            .or_insert_with(|| "true".into());
    }
    if let Some(canvas) = canvas
        && let Some(aspect) = schema.params.iter().find(|p| p.name == "aspect_ratio")
        && !params.contains_key("aspect_ratio")
    {
        let target = f64::from(canvas.width) / f64::from(canvas.height);
        if let Some(nearest) = aspect
            .choices
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|s| {
                let (w, h) = s.split_once(':')?;
                Some((s, w.parse::<f64>().ok()? / h.parse::<f64>().ok()?))
            })
            .filter(|(_, ratio)| ratio.is_finite() && *ratio > 0.0)
            .min_by(|(_, a), (_, b)| (a / target).ln().abs().total_cmp(&(b / target).ln().abs()))
        {
            params.insert("aspect_ratio".into(), nearest.0.into());
        }
    }
    let job = Job {
        model: selected.into(),
        prompt: prompt.into(),
        start_image,
        params,
        project: None,
    };
    job_args("cost", &job, &schema.params)?;
    Ok(job)
}

fn job_args(action: &str, job: &Job, schema: &[Param]) -> Result<Vec<OsString>> {
    identifier(&job.model, "model")?;
    ensure!(
        !job.prompt.trim().is_empty(),
        "write a prompt before checking the price"
    );
    ensure!(
        !job.prompt.contains('\0'),
        "the prompt contains a null character"
    );
    let mut command = args(&["generate", action, &job.model, "--prompt"]);
    command.push(job.prompt.clone().into());
    if let Some(path) = &job.start_image {
        media_file(path)?;
        let param = ["start_image", "image", "image_references"]
            .iter()
            .find(|name| schema.iter().any(|p| p.name == **name))
            .context("this model does not accept a start image; choose another model")?;
        command.push(format!("--{}", param.replace('_', "-")).into());
        command.push(fs::canonicalize(path)?.into_os_string());
    }
    for (name, value) in &job.params {
        identifier(name, "parameter name")?;
        let param = schema
            .iter()
            .find(|p| p.name == *name)
            .with_context(|| format!("Higgsfield model has no parameter {name}"))?;
        let kind = param.kind.strip_suffix("|null").unwrap_or(&param.kind);
        ensure!(
            ![
                "prompt",
                "json",
                "wait",
                "timeout",
                "quiet",
                "workspace",
                "config"
            ]
            .contains(&name.as_str())
                && (kind != "string"
                    || ![
                        "image",
                        "video",
                        "audio",
                        "file",
                        "path",
                        "reference",
                        "items",
                        "url",
                        "mask",
                        "input"
                    ]
                    .iter()
                    .any(|part| name.contains(part)))
                && matches!(kind, "string" | "boolean" | "integer" | "number")
                && !value.starts_with('@')
                && !value.contains('\0'),
            "parameter {name} cannot read or upload files; use the start image field (uploaded to Higgsfield)"
        );
        let scalar = if kind == "boolean" {
            Value::Bool(
                value
                    .parse()
                    .with_context(|| format!("{name} must be true or false"))?,
            )
        } else if kind == "integer" {
            Value::from(
                value
                    .parse::<i64>()
                    .with_context(|| format!("{name} must be an integer"))?,
            )
        } else if kind == "number" {
            let number: f64 = value
                .parse()
                .with_context(|| format!("{name} must be a number"))?;
            ensure!(number.is_finite(), "{name} must be a finite number");
            Value::from(number)
        } else {
            Value::String(value.clone())
        };
        ensure!(
            param.choices.is_empty() || param.choices.contains(&scalar),
            "{name} is not one of this model's choices"
        );
        ensure!(
            !["batch_size", "num_variants"].contains(&name.as_str()) || value == "1",
            "VeeCut generates one result at a time; {name} must be 1"
        );
        command.push(format!("--{}", name.replace('_', "-")).into());
        command.push(value.into());
    }
    command.push("--json".into());
    Ok(command)
}

fn media_file(path: &Path) -> Result<MediaKind> {
    let mut file = open_media(path)?;
    let mut head = [0; 16];
    let read = file.read(&mut head)?;
    footage::sniff(&head[..read])
        .map(|(_, kind)| kind)
        .filter(|kind| !kind.is_audio())
        .context("the start image must be a picture or video, not a document")
}

/// MCP checks before quoting: a price check also uploads the start image.
pub fn confined_image(ws: &Workspace, path: &Path) -> Result<PathBuf> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        ws.root.join(path)
    };
    let path = fs::canonicalize(path).context("the start image does not exist")?;
    let root = fs::canonicalize(&ws.root)?;
    ensure!(
        path.starts_with(root),
        "the start image must be inside the workspace; symlink escapes are refused"
    );
    media_file(&path)?;
    Ok(path)
}

fn open_media(path: &Path) -> Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .with_context(|| format!("reading start image {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "the start image must be a picture or video file"
    );
    Ok(file)
}

/// Private, stable copy held until the CLI finishes. MCP cannot replace this path.
#[derive(Debug)]
pub struct ConfinedUpload(tempfile::NamedTempFile);

impl ConfinedUpload {
    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// Verifies the opened file's real location, then snapshots that handle before any network call.
pub fn snapshot_image(ws: &Workspace, path: &Path) -> Result<ConfinedUpload> {
    let path = confined_image(ws, path)?;
    let mut input = open_media(&path)?;
    ensure!(
        opened_path(&input)?.starts_with(fs::canonicalize(&ws.root)?),
        "the start image changed to a file outside the workspace; upload refused"
    );
    let mut head = [0; 16];
    let count = input.read(&mut head)?;
    let (ext, kind) = footage::sniff(&head[..count])
        .filter(|(_, kind)| !kind.is_audio())
        .context("the start image must be a picture or video")?;
    let cap = kind.cap();
    ensure!(
        input.metadata()?.len() <= cap,
        "the start image is over the {} MB upload limit",
        cap / (1024 * 1024)
    );
    input.rewind()?;
    let mut snapshot = tempfile::Builder::new()
        .prefix("veecut-higgsfield-")
        .suffix(&format!(".{ext}"))
        .tempfile()?;
    let copied = std::io::copy(&mut input.take(cap + 1), &mut snapshot)?;
    ensure!(copied <= cap, "the start image grew past the upload limit");
    snapshot.flush()?;
    Ok(ConfinedUpload(snapshot))
}

fn opened_path(file: &fs::File) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let mut path = [0 as libc::c_char; libc::PATH_MAX as usize];
        // SAFETY: the descriptor is open, and F_GETPATH receives PATH_MAX writable bytes.
        ensure!(
            unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } != -1,
            "could not verify the opened start image's location"
        );
        // SAFETY: successful F_GETPATH writes a null-terminated path into this buffer.
        let path = unsafe { std::ffi::CStr::from_ptr(path.as_ptr()) };
        Ok(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .context("could not verify the opened start image's location")
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
        let mut path = vec![0u16; 32_768];
        // SAFETY: the file owns the handle and the buffer is writable for its declared length.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                0,
            )
        };
        ensure!(
            count > 0 && (count as usize) < path.len(),
            "could not verify the opened start image's location"
        );
        Ok(PathBuf::from(OsString::from_wide(&path[..count as usize])))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = file;
        bail!("secure Higgsfield start-image uploads require macOS, Linux or Windows");
    }
}

/// How long a song is when nobody says it: as long as the edit, within what the model makes.
pub fn song_seconds(project: &Project) -> f64 {
    let (shortest, longest) = SONG_SECONDS;
    match project.duration().ceil() {
        long if long > 0.0 => long.clamp(shortest, longest),
        _ => 30.0,
    }
}

/// Rejects known impossible placements before a paid job. Import validates actual result duration.
pub fn validate_placement(job: &Job, media: Media, at: f64) -> Result<()> {
    let duration = match media {
        Media::Image => 3.0,
        _ => job
            .params
            .get("duration")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0),
    };
    ensure!(
        at.is_finite()
            && (0.0..86_400.0).contains(&at)
            && duration.is_finite()
            && duration >= 0.0
            && at + duration <= 86_400.0,
        "The result and its length must fit within 86400 seconds; choose an earlier time before generating"
    );
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Spend {
    created_at: String,
    job_id: String,
    model: String,
    credits: f64,
    workspace: PathBuf,
}

fn spend_entries(home: &Path) -> Result<Vec<Spend>> {
    let text = match fs::read_to_string(home.join(LEDGER)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(e)
                .context("cannot read the Higgsfield spend ledger; no job will be created");
        }
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let spend: Spend = serde_json::from_str(line)
                .context("Higgsfield spend ledger is damaged; no job will be created")?;
            ensure!(
                spend.credits.is_finite() && spend.credits >= 0.0,
                "Higgsfield spend ledger has invalid credits"
            );
            DateTime::parse_from_rfc3339(&spend.created_at)
                .context("Higgsfield spend ledger has an invalid date")?;
            Ok(spend)
        })
        .collect()
}

fn read_spend(home: &Path) -> Result<f64> {
    let since = Utc::now() - chrono::Duration::hours(24);
    Ok(spend_entries(home)?
        .iter()
        .filter(|entry| {
            DateTime::parse_from_rfc3339(&entry.created_at).is_ok_and(|date| date >= since)
        })
        .map(|entry| entry.credits)
        .sum())
}

#[derive(Serialize, Deserialize)]
struct PendingCreation {
    #[serde(default)]
    creation_id: String,
    workspace: PathBuf,
    job: Job,
    credits: f64,
    created_at: String,
    media: Media,
    display_name: String,
    #[serde(default)]
    job_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecoveryCandidate {
    pub job_id: String,
    pub created_at: String,
    pub status: String,
    pub inputs_match: bool,
}

/// The exact creation reviewed before the person is asked to choose a result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecoveryReview {
    pub creation_id: String,
    pub candidates: Vec<RecoveryCandidate>,
    pub list_error: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct RecoveryConfirmation<'a> {
    pub creation_id: &'a str,
    pub choice: &'a str,
}

/// Fingerprints the initial record once. Returned job IDs do not change this identity.
fn assign_creation_identity(pending: &mut PendingCreation) -> Result<bool> {
    if !pending.creation_id.is_empty() {
        return Ok(false);
    }
    pending.creation_id = format!("{:x}", Sha256::digest(serde_json::to_vec(pending)?));
    Ok(true)
}

fn pending_creation(home: &Path) -> Result<Option<PendingCreation>> {
    match fs::read(home.join("higgsfield-create.json")) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)
            .context("Higgsfield's interrupted-creation record is unreadable; keep it and repair it before generating")?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("cannot read Higgsfield's interrupted-creation record"),
    }
}

pub fn has_pending_creation() -> bool {
    config::home().join("higgsfield-create.json").exists()
}

/// As many of the newest jobs as VeeCut asks for.
const LISTED: usize = 100;

fn listed_jobs(hf: &Higgsfield) -> Result<Vec<Value>> {
    let size = LISTED.to_string();
    let response = hf.json(&["generate", "list", "--size", &size], REQUEST_TIMEOUT)
        .context("Could not check an interrupted Higgsfield creation; run `veecut generate jobs --reconcile`")?;
    match response {
        Value::Array(rows) => Ok(rows),
        _ => {
            bail!("Higgsfield sent an unreadable job list; run `veecut generate jobs --reconcile`")
        }
    }
}

/// Whether Higgsfield's own list shows that nothing came of an interrupted creation, so that
/// another one pays nothing twice. The list has to reach back past it, the creation has to be
/// some minutes old, and no job for the same words may be near it that VeeCut does not know: two
/// clocks can differ.
fn made_nothing(home: &Path, pending: &PendingCreation, rows: &[Value]) -> Result<bool> {
    let started = DateTime::parse_from_rfc3339(&pending.created_at)?;
    let near = started - chrono::Duration::hours(1);
    let known = spend_entries(home)?;
    let time = |row: &Value| {
        let date = row.get("created_at").and_then(Value::as_str)?;
        DateTime::parse_from_rfc3339(date).ok()
    };
    let reaches = rows.len() < LISTED || rows.iter().any(|row| time(row).is_some_and(|t| t < near));
    let ours = |row: &Value| {
        let id = row.get("id").and_then(Value::as_str);
        let known = known.iter().any(|spend| Some(&*spend.job_id) == id);
        !known
            && row.get("job_type").and_then(Value::as_str) == Some(&pending.job.model)
            && row.pointer("/params/prompt").and_then(Value::as_str) == Some(&pending.job.prompt)
            && time(row).is_none_or(|t| t >= near)
    };
    Ok(Utc::now() - started.to_utc() >= SURE_AFTER && reaches && !rows.iter().any(ours))
}

fn candidates(rows: &[Value], pending: &PendingCreation) -> Result<Vec<RecoveryCandidate>> {
    if !pending.job_ids.is_empty() {
        return Ok(pending
            .job_ids
            .iter()
            .map(|id| RecoveryCandidate {
                job_id: id.clone(),
                created_at: pending.created_at.clone(),
                status: "pending".into(),
                inputs_match: true,
            })
            .collect());
    }
    let after = DateTime::parse_from_rfc3339(&pending.created_at)?;
    let mut found = Vec::new();
    for row in rows {
        if row.get("job_type").and_then(Value::as_str) != Some(&pending.job.model)
            || row.pointer("/params/prompt").and_then(Value::as_str) != Some(&pending.job.prompt)
        {
            continue;
        }
        let Some(date) = row.get("created_at").and_then(Value::as_str) else {
            continue;
        };
        let Ok(time) = DateTime::parse_from_rfc3339(date) else {
            continue;
        };
        if time < after {
            continue;
        }
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        identifier(id, "job id")?;
        found.push(RecoveryCandidate {
            job_id: id.into(),
            created_at: date.into(),
            status: row
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .into(),
            inputs_match: pending.job.start_image.is_none()
                && pending.job.params.iter().all(|(key, value)| {
                    row.get("params")
                        .and_then(|params| params.get(key))
                        .is_some_and(|actual| match actual {
                            Value::String(actual) => actual == value,
                            Value::Bool(actual) => value.parse::<bool>().ok() == Some(*actual),
                            Value::Number(actual) => value
                                .parse::<serde_json::Number>()
                                .is_ok_and(|number| *actual == number),
                            _ => false,
                        })
                }),
        });
    }
    Ok(found)
}

/// Captures the record identity and candidates together under the spend lock.
/// A failed list still returns the identity, so a human can confirm a directly checked job ID.
pub fn recovery_candidates(hf: &Higgsfield) -> Result<Option<RecoveryReview>> {
    let home = config::home();
    if !has_pending_creation() {
        return Ok(None);
    }
    let _lock = fsutil::lock(&home.join("higgsfield-spend.lock"))?
        .context("Higgsfield spend control requires file locking on this filesystem")?;
    let Some(mut pending) = pending_creation(&home)? else {
        return Ok(None);
    };
    if assign_creation_identity(&mut pending)? {
        fsutil::write_atomic(
            &home.join("higgsfield-create.json"),
            &serde_json::to_vec_pretty(&pending)?,
        )?;
    }
    let listed = match pending.job_ids.is_empty() {
        true => listed_jobs(hf),
        false => Ok(Vec::new()),
    };
    let (candidates, list_error) = match listed.and_then(|rows| candidates(&rows, &pending)) {
        Ok(rows) => (rows, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    Ok(Some(RecoveryReview {
        creation_id: pending.creation_id,
        candidates,
        list_error,
    }))
}

fn persist_created(home: &Path, pending: &PendingCreation, ids: &[String]) -> Result<()> {
    ensure!(!ids.is_empty(), "Higgsfield returned no job ids");
    let ws = Workspace {
        root: pending.workspace.clone(),
    };
    let mut existing_spend = spend_entries(home)?;
    let existing_jobs = jobs(&ws)?;
    let mut ledger = OpenOptions::new().create(true).append(true).open(home.join(LEDGER))
        .context("cannot write the Higgsfield spend ledger; run `veecut generate jobs --reconcile` after fixing the write error")?;
    for id in ids {
        identifier(id, "job id")?;
        let credits = pending.credits / ids.len() as f64;
        if !existing_jobs.iter().any(|record| record.job_id == *id) {
            record_job(&ws, &JobRecord {
                job_id: id.clone(), model: pending.job.model.clone(), prompt: pending.job.prompt.clone(),
                params: pending.job.params.clone(), credits, created_at: pending.created_at.clone(),
                project: pending.job.project.clone(), status: "pending".into(), path: None,
                media: pending.media, display_name: pending.display_name.clone(),
            }).with_context(|| format!("job {id} exists; run `veecut generate jobs --reconcile` after fixing the history write error"))?;
        }
        if !existing_spend.iter().any(|entry| entry.job_id == *id) {
            let spend = Spend {
                created_at: pending.created_at.clone(),
                job_id: id.clone(),
                model: pending.job.model.clone(),
                credits,
                workspace: ws.root.clone(),
            };
            let mut line = serde_json::to_vec(&spend)?;
            line.push(b'\n');
            ledger.write_all(&line).and_then(|_| ledger.sync_all())
                .with_context(|| format!("job {id} exists; run `veecut generate jobs --reconcile` after fixing the ledger write error"))?;
            existing_spend.push(spend);
        }
    }
    fs::remove_file(home.join("higgsfield-create.json"))
        .context("the jobs were saved; run `veecut generate jobs --reconcile` to finish clearing the recovery record")?;
    fsutil::sync_dir(home);
    Ok(())
}

fn reconcile_locked(
    home: &Path,
    hf: &Higgsfield,
    confirmation: Option<RecoveryConfirmation<'_>>,
) -> Result<Vec<String>> {
    let Some(mut pending) = pending_creation(home)? else {
        ensure!(confirmation.is_none(), "{RECOVERY_CHANGED}");
        return Ok(Vec::new());
    };
    assign_creation_identity(&mut pending)?;
    let choice = if let Some(confirmation) = confirmation {
        ensure!(
            confirmation.creation_id == pending.creation_id,
            "{RECOVERY_CHANGED}"
        );
        Some(confirmation.choice)
    } else {
        None
    };
    if choice == Some("none") {
        ensure!(
            pending.job_ids.is_empty(),
            "Higgsfield already returned job IDs; select the created job instead of none"
        );
        fs::remove_file(home.join("higgsfield-create.json"))?;
        fsutil::sync_dir(home);
        return Ok(Vec::new());
    }
    let ids: Vec<String> = if let Some(choice) = choice {
        identifier(choice, "job id")?;
        if pending.job_ids.is_empty() {
            let row = hf.json(&["generate", "get", choice], CHECK_TIMEOUT)?;
            ensure!(
                row.get("id").and_then(Value::as_str) == Some(choice)
                    && row.get("job_type").and_then(Value::as_str) == Some(&pending.job.model)
                    && row.pointer("/params/prompt").and_then(Value::as_str)
                        == Some(&pending.job.prompt),
                "that Higgsfield job does not match the interrupted model and prompt"
            );
            vec![choice.into()]
        } else {
            ensure!(
                pending.job_ids.iter().any(|id| id == choice),
                "choose one of the returned Higgsfield job IDs"
            );
            pending.job_ids.clone()
        }
    } else {
        let rows = match pending.job_ids.is_empty() {
            true => listed_jobs(hf)?,
            false => Vec::new(),
        };
        let found = candidates(&rows, &pending)?;
        if pending.job_ids.is_empty() && found.is_empty() {
            ensure!(made_nothing(home, &pending, &rows)?, "{UNSURE}");
            fs::remove_file(home.join("higgsfield-create.json"))?;
            fsutil::sync_dir(home);
            return Ok(Vec::new());
        }
        ensure!(
            !pending.job_ids.is_empty() || (found.len() == 1 && found[0].inputs_match),
            "Interrupted Higgsfield creation has {} possible jobs but cannot be matched safely; run `veecut generate jobs --reconcile` to choose the result.",
            found.len()
        );
        found
            .into_iter()
            .map(|candidate| candidate.job_id)
            .collect()
    };
    pending.job_ids = ids.clone();
    fsutil::write_atomic(
        &home.join("higgsfield-create.json"),
        &serde_json::to_vec_pretty(&pending)?,
    )?;
    persist_created(home, &pending, &ids)?;
    Ok(ids)
}

/// Recovers under the spend lock. Human confirmation is valid only for the reviewed creation.
pub fn reconcile(
    hf: &Higgsfield,
    confirmation: Option<RecoveryConfirmation<'_>>,
) -> Result<Vec<String>> {
    let home = config::home();
    if !has_pending_creation() {
        ensure!(confirmation.is_none(), "{RECOVERY_CHANGED}");
        return Ok(Vec::new());
    }
    let _lock = fsutil::lock(&home.join("higgsfield-spend.lock"))?
        .context("Higgsfield spend control requires file locking on this filesystem")?;
    reconcile_locked(&home, hf, confirmation)
}

/// An unreadable ledger is treated as fully spent, never as zero credits.
pub fn spent_today(home: &Path) -> f64 {
    read_spend(home).unwrap_or(f64::INFINITY)
}

/// Lets batch callers propagate spend refusals rather than treating them as missing pictures.
#[derive(Debug)]
struct SpendRefusal(anyhow::Error);

impl std::fmt::Display for SpendRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

impl std::error::Error for SpendRefusal {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

/// A paid job that finished on Higgsfield but whose file did not download after a retry. Fetching
/// it again is free, so the message names the command that does.
#[derive(Debug)]
pub struct DownloadFailed {
    pub job_id: String,
}

impl std::fmt::Display for DownloadFailed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Higgsfield job {} finished, but its file did not download; fetch it again (free) with `veecut generate wait {}`",
            self.job_id, self.job_id
        )
    }
}

fn check_limits(quote: f64, accepted: f64, spent: f64, limits: &Limits) -> Result<()> {
    ensure!(
        accepted.is_finite() && accepted >= 0.0,
        "accepted credits must be a finite, non-negative number"
    );
    ensure!(
        limits.per_job.is_finite()
            && limits.per_job >= 0.0
            && limits.per_day.is_finite()
            && limits.per_day >= 0.0,
        "Higgsfield limits must be finite, non-negative numbers; change the limits behind the gear of Media > Generate in Studio, or [higgsfield] in {}",
        config::Config::path().display()
    );
    let settings = || {
        format!(
            "change the limits behind the gear of Media > Generate in Studio, or [higgsfield] in {}",
            config::Config::path().display()
        )
    };
    ensure!(
        quote <= limits.per_job,
        "{quote} credits exceeds max_credits_per_job = {}; {}",
        limits.per_job,
        settings()
    );
    ensure!(
        spent + quote <= limits.per_day,
        "{spent} credits spent in the last 24 h + {quote} credits exceeds max_credits_per_day = {}; {}",
        limits.per_day,
        settings()
    );
    ensure!(
        (quote - accepted).abs() <= 0.01 + f64::EPSILON,
        "the price changed to {quote} credits (you accepted {accepted}); check the price and approve again"
    );
    Ok(())
}

/// Refuses several jobs, together `total`, that the person's limits do not allow, before the first
/// of them is paid. One job's limit is for each of them, as it is for pictures.
pub(crate) fn allow_batch(prices: &[f64], total: f64, limits: &Limits) -> Result<()> {
    let spent = read_spend(&config::home())?;
    for price in prices {
        check_limits(*price, *price, spent, limits)?;
    }
    let together = Limits {
        per_job: total,
        ..limits.clone()
    };
    check_limits(total, total, spent, &together)
}

pub fn jobs(ws: &Workspace) -> Result<Vec<JobRecord>> {
    let path = ws.root.join(".veecut").join(JOBS);
    match fs::read(&path) {
        Ok(bytes) => {
            let mut records: Vec<JobRecord> = serde_json::from_slice(&bytes).context(
                "Higgsfield job history is unreadable; keep it and repair it before generating",
            )?;
            records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
            Ok(records)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).context("cannot read Higgsfield job history"),
    }
}

fn record_job(ws: &Workspace, record: &JobRecord) -> Result<()> {
    let dir = ws.root.join(".veecut");
    fs::create_dir_all(&dir)?;
    let _lock = fsutil::lock(&dir.join("higgsfield-jobs.lock"))?
        .context("Higgsfield jobs require file locking on this filesystem")?;
    let mut records = jobs(ws)?;
    if let Some(old) = records.iter_mut().find(|j| j.job_id == record.job_id) {
        *old = record.clone();
    } else {
        records.push(record.clone());
    }
    fsutil::write_atomic(&dir.join(JOBS), &serde_json::to_vec_pretty(&records)?)
}

#[allow(clippy::too_many_arguments)]
pub fn generate(
    ws: &Workspace,
    hf: &Higgsfield,
    job: &Job,
    accepted: f64,
    limits: &Limits,
    wait: Duration,
    stop: &Stop,
    progress: &mut dyn FnMut(&str),
) -> Result<Outcome> {
    ensure!(
        !stop.is_stopped(),
        "generation cancelled before creating a job"
    );
    let home = config::home();
    fs::create_dir_all(&home)?;
    // ponytail: serialize creation across workspaces; waiting/downloads release this lock.
    let spend_lock = fsutil::lock(&home.join("higgsfield-spend.lock"))?
        .context("Higgsfield spend control requires file locking on this filesystem")?;
    let previous = pending_creation(&home)?;
    let recovered = reconcile_locked(&home, hf, None)?;
    if let Some(previous) = previous.as_ref()
        && previous.workspace == ws.root
        && previous.job == *job
        && let Some(id) = recovered.first()
    {
        drop(spend_lock);
        progress("Recovered the interrupted Higgsfield job");
        return resume(ws, hf, id, wait, stop, progress);
    }
    if let Some(previous) = previous
        && let Some(id) = recovered.first()
    {
        ensure!(
            !speak::is_higgsfield_room(&previous.workspace),
            "A voice-over was interrupted while Higgsfield made it. VeeCut has found it again, and nothing new was made. Try this again."
        );
        bail!(
            "Recovered Higgsfield job {id} in {}. No new job was created; open that workspace and run `veecut generate wait {id}`.",
            previous.workspace.display()
        );
    }
    let info = hf.model(&job.model)?;
    progress("Checking the current price");
    let quote = hf.quote_with(job, &info)?;
    check_limits(
        quote,
        accepted,
        read_spend(&home).map_err(SpendRefusal)?,
        limits,
    )
    .map_err(SpendRefusal)?;
    let argv = job_args("create", job, &info.params)?;
    let history = ws.root.join(".veecut");
    fs::create_dir_all(&history)?;
    let existing = jobs(ws)?;
    if !history.join(JOBS).exists() {
        fsutil::write_atomic(&history.join(JOBS), &serde_json::to_vec_pretty(&existing)?)?;
    }
    fsutil::ensure_writable(&history.join(JOBS))?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join(LEDGER))
        .context("cannot write the Higgsfield spend ledger; no job was created")?;
    ensure!(
        !stop.is_stopped(),
        "generation cancelled before creating a job"
    );
    progress("Creating a Higgsfield job");
    // Do not cancel creation after sending it: first recover and persist the server's job id.
    let uncertain = home.join("higgsfield-create.json");
    let mut pending = PendingCreation {
        creation_id: String::new(),
        workspace: ws.root.clone(),
        job: job.clone(),
        credits: quote,
        created_at: Utc::now().to_rfc3339(),
        media: info.media,
        display_name: info.display_name,
        job_ids: Vec::new(),
    };
    assign_creation_identity(&mut pending)?;
    fsutil::write_atomic(&uncertain, &serde_json::to_vec_pretty(&pending)?)?;
    let output = hf.run(&argv, REQUEST_TIMEOUT, None)?
        .context("Higgsfield creation timed out; run `veecut generate jobs --reconcile` to recover it before generating again")?;
    let value = decode(output).map_err(|error| {
        anyhow!(
            "{error:#}\nIn case it was made after all, VeeCut looks for it before it makes another."
        )
    })?;
    let ids: Vec<String> = serde_json::from_value(value)
        .context("Higgsfield did not return job ids; run `veecut generate jobs --reconcile`")?;
    ensure!(
        !ids.is_empty(),
        "Higgsfield returned no job id; check `higgsfield generate list` before creating another"
    );
    pending.job_ids = ids.clone();
    fsutil::write_atomic(&uncertain, &serde_json::to_vec_pretty(&pending)?)?;
    persist_created(&home, &pending, &ids)?;
    drop(spend_lock);
    resume(ws, hf, &ids[0], wait, stop, progress)
}

fn lock_until(path: &Path, deadline: Instant, stop: &Stop) -> Result<Option<fs::File>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    while !stop.is_stopped() && Instant::now() < deadline {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(anyhow!("cannot lock Higgsfield download: {error}")),
        }
    }
    Ok(None)
}

pub fn resume(
    ws: &Workspace,
    hf: &Higgsfield,
    job_id: &str,
    wait: Duration,
    stop: &Stop,
    progress: &mut dyn FnMut(&str),
) -> Result<Outcome> {
    identifier(job_id, "job id")?;
    let mut record = jobs(ws)?
        .into_iter()
        .find(|j| j.job_id == job_id)
        .context("this Higgsfield job is not in the workspace's history")?;
    let done = |path| {
        Outcome::Done(Generated {
            path,
            job_id: job_id.into(),
            credits: record.credits,
            media: record.media,
        })
    };
    if let Some(path) = &record.path
        && path.is_file()
        && footage::source_for(path)?.is_some()
        && crate::media::probe(path).is_ok()
    {
        return Ok(done(path.clone()));
    }
    if stop.is_stopped() || wait.is_zero() {
        return Ok(Outcome::Running {
            job_id: job_id.into(),
        });
    }
    progress(&format!("Waiting for Higgsfield job {job_id}"));
    let started = Instant::now();
    let timeout = format!("{}s", wait.as_secs_f64().max(0.001));
    let argv = args(&[
        "generate",
        "wait",
        job_id,
        "--json",
        "--quiet",
        "--timeout",
        &timeout,
    ]);
    let Some(output) = hf.run(&argv, wait, Some(stop))? else {
        return Ok(Outcome::Running {
            job_id: job_id.into(),
        });
    };
    let value = if output.status.success() {
        decode(output)?
    } else {
        // The CLI can time out before our clock. Check only within the caller's remaining wait.
        let remaining = wait.saturating_sub(started.elapsed());
        let argv = args(&["generate", "get", job_id, "--json"]);
        let check = hf.ask(&argv, remaining.min(CHECK_TIMEOUT), Some(stop))?;
        match check {
            Some(output) if output.status.success() => decode(output)?,
            None => {
                return Ok(Outcome::Running {
                    job_id: job_id.into(),
                });
            }
            _ => {
                return Err(anyhow!(
                    "{}\nJob {job_id} remains resumable.",
                    safe_error(&String::from_utf8_lossy(&output.stderr))
                ));
            }
        }
    };
    let status = value
        .get("status")
        .and_then(Value::as_str)
        .context("Higgsfield job response has no status")?;
    if matches!(status, "failed" | "cancelled" | "canceled" | "error") {
        record.status = status.into();
        record_job(ws, &record)?;
        bail!(
            "Higgsfield job {job_id} {status}; check the job in Higgsfield before creating another"
        );
    }
    if status != "completed" {
        return Ok(Outcome::Running {
            job_id: job_id.into(),
        });
    }
    let url = value
        .get("result_url")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .context("Higgsfield completed the job without a downloadable result URL")?;
    progress("Downloading AI-generated media");
    let model = &record.display_name;
    // A list of songs shows no picture of them, so each is called what was asked for.
    let (title, with) = match record.media.is_heard() {
        true => (first_words(&record.prompt), format!(" ({model})")),
        false => (model.clone(), String::new()),
    };
    let source = Source {
        url: format!("https://higgsfield.ai/?job_id={job_id}"),
        title: format!("{title} (AI-generated)"),
        license: LICENSE.into(),
        provider: "higgsfield".into(),
        credit: Some(format!(
            "AI-generated with Higgsfield{with}. Job {job_id}. Prompt: {}",
            record.prompt
        )),
        retrieved: record.created_at.chars().take(10).collect(),
        ..Source::default()
    };
    let deadline = started + wait;
    let Some(_download_lock) = lock_until(
        &ws.root.join(".veecut/higgsfield-download.lock"),
        deadline,
        stop,
    )?
    else {
        return Ok(Outcome::Running {
            job_id: job_id.into(),
        });
    };
    let fetch = || {
        footage::fetch_generated(
            ws,
            job_id,
            url,
            record.media.into(),
            &source,
            stop,
            deadline,
        )
    };
    // The job is paid and finished, so downloading again costs nothing: one more try covers a
    // passing network or CDN hiccup before anyone has to step in.
    let fetched = fetch().or_else(|first| {
        if stop.is_stopped() || Instant::now() >= deadline {
            return Err(first);
        }
        thread::sleep(Duration::from_secs(1));
        fetch()
    });
    let path = match fetched {
        Ok(path) => path,
        Err(_) if stop.is_stopped() || Instant::now() >= deadline => {
            return Ok(Outcome::Running {
                job_id: job_id.into(),
            });
        }
        Err(error) => {
            return Err(error.context(DownloadFailed {
                job_id: job_id.into(),
            }));
        }
    };
    record.status = "completed".into();
    record.path = Some(path.clone());
    record_job(ws, &record)?;
    Ok(Outcome::Done(Generated {
        path,
        job_id: job_id.into(),
        credits: record.credits,
        media: record.media,
    }))
}

/// "A calm guitar song about…"
fn first_words(prompt: &str) -> String {
    const LONG: usize = 40;
    let mut short = String::new();
    for word in prompt.split_whitespace() {
        if !short.is_empty() {
            if short.chars().count() + word.chars().count() >= LONG {
                return short + "…";
            }
            short.push(' ');
        }
        short.extend(word.chars().take(LONG));
    }
    short
}

/// Imports through the shared asset reader, then commits validated ops. None imports only. A song
/// plays under the whole edit instead of the music there; anything else starts at `at`.
pub fn import(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    generated: &Generated,
    at: Option<f64>,
) -> Result<String> {
    if let Some(at) = at {
        ensure!(
            at.is_finite() && at >= 0.0,
            "The time must be finite and non-negative"
        );
    }
    let mut staged = project.clone();
    if at.is_some() && generated.media == Media::Song {
        recipes::set_music(ws, &mut staged, project_dir, &generated.path)?;
        let id = recipes::music(&staged).map(|song| song.id.clone());
        *project = staged;
        return id.context("the song is not on the timeline");
    }
    let role = generated.media.role();
    let id = ws.asset_for(&mut staged, project_dir, &generated.path, role)?;
    if let Some(at) = at {
        ops::apply(
            &mut staged,
            &Op::AddClip {
                asset: id.clone(),
                track: None,
                start: Some(at),
                index: None,
                src_in: 0.0,
                duration: None,
                frame: None,
                volume: None,
                duck: None,
            },
        )?;
    }
    *project = staged;
    Ok(id)
}

#[cfg(test)]
mod tests;
