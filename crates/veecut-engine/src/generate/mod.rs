//! Higgsfield's official CLI owns sign-in. VeeCut passes argv, never tokens or a shell.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config;
use crate::footage::{self, MediaKind};
use crate::fsutil;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Canvas, Project, Source};
use crate::workspace::Workspace;

const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
const LEDGER: &str = "higgsfield-spend.jsonl";
const JOBS: &str = "higgsfield-jobs.json";
const LICENSE: &str = "Made with Higgsfield under your plan";
pub const IMAGE_MODEL: &str = "gpt_image_2_6";
pub const VIDEO_MODEL: &str = "seedance_2_5";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    Video,
    Image,
}

impl From<Media> for MediaKind {
    fn from(value: Media) -> Self {
        match value {
            Media::Video => Self::Video,
            Media::Image => Self::Image,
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
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let value = match self {
            Self::Ready { plan, credits } => serde_json::json!({"status":"ready", "plan":plan, "credits":credits}),
            Self::NotInstalled => serde_json::json!({"status":"not_installed"}),
            Self::SignedOut => serde_json::json!({"status":"signed_out"}),
            Self::NoWorkspace => serde_json::json!({"status":"no_workspace"}),
            Self::CheckFailed(message) => serde_json::json!({"status":"check_failed", "message":message}),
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

#[derive(Clone, Debug)]
pub struct Higgsfield {
    program: PathBuf,
    npm: bool,
    blocked_shim: bool,
}

#[derive(Deserialize)]
struct ModelInfo {
    display_name: String,
    #[serde(rename = "type")]
    media: Media,
    params: Vec<Param>,
}

impl Higgsfield {
    pub fn find() -> Option<Self> {
        if let Some(path) = std::env::var_os("VEECUT_HIGGSFIELD") {
            return Self::resolve(Path::new(&path));
        }
        let paths = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&paths) {
            if let Some(found) = Self::resolve(&dir.join("higgsfield")) {
                return Some(found);
            }
            #[cfg(windows)]
            for ext in std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
                .split(';')
            {
                if let Some(found) = Self::resolve(&dir.join(format!("higgsfield{ext}"))) {
                    return Some(found);
                }
            }
        }
        None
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
            e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat")
        });
        if shim {
            let vendor = real.parent()?.join("node_modules/@higgsfield/cli/vendor/hf.exe");
            if vendor.is_file() {
                return Some(Self { program: vendor, npm: true, blocked_shim: false });
            }
        }
        Some(Self { program: real, npm: false, blocked_shim: shim })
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
        // A shell shim must never run, even when a caller bypasses the readiness row.
        if self.blocked_shim {
            command = Command::new(self.program.with_file_name("higgsfield-native-binary-required"));
        }
        command.args(["auth", "login"]);
        command
    }

    pub fn logout(&self) -> Result<()> {
        self.json(&["auth", "logout"], CHECK_TIMEOUT).map(|_| ())
    }

    pub fn status(&self) -> Readiness {
        let result = self.run(&args(&["account", "status", "--json"]), CHECK_TIMEOUT, None);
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
                    _ => Readiness::CheckFailed("Higgsfield sent an unreadable account status; check again.".into()),
                }
            }
            Ok(Some(output)) => Readiness::CheckFailed(safe_error(&String::from_utf8_lossy(&output.stderr))),
            Ok(None) => Readiness::CheckFailed("Higgsfield did not answer within 15 seconds; check again.".into()),
            Err(_) if !self.program.is_file() && !self.blocked_shim => Readiness::NotInstalled,
            Err(e) => Readiness::CheckFailed(e.to_string()),
        }
    }

    pub fn workspaces(&self) -> Result<Vec<(String, String)>> {
        #[derive(Deserialize)]
        struct BillingWorkspace { id: String, name: String }
        let value = self.json(&["workspace", "list"], CHECK_TIMEOUT)?;
        let rows: Vec<BillingWorkspace> = serde_json::from_value(value)
            .context("Higgsfield sent an unreadable workspace list")?;
        Ok(rows.into_iter().map(|row| (row.id, row.name)).collect())
    }

    pub fn set_workspace(&self, id: &str) -> Result<()> {
        identifier(id, "workspace id")?;
        self.json(&["workspace", "set", id], CHECK_TIMEOUT).map(|_| ())
    }

    pub fn models(&self, media: Media) -> Result<Vec<Model>> {
        #[derive(Deserialize)]
        struct Entry { job_set_type: String, name: String }
        let kind = match media { Media::Video => "--video", Media::Image => "--image" };
        let value = self.json(&["model", "list", kind], REQUEST_TIMEOUT)?;
        let rows: Vec<Entry> = serde_json::from_value(value)
            .context("Higgsfield sent an unreadable model list")?;
        Ok(rows.into_iter().map(|m| Model { id: m.job_set_type, name: m.name }).collect())
    }

    pub fn params(&self, model: &str) -> Result<Vec<Param>> {
        Ok(self.model(model)?.params)
    }

    fn model(&self, model: &str) -> Result<ModelInfo> {
        identifier(model, "model")?;
        serde_json::from_value(self.json(&["model", "get", model], REQUEST_TIMEOUT)?)
            .context("Higgsfield sent an unreadable model description")
    }

    pub fn quote(&self, job: &Job) -> Result<f64> {
        let schema = self.model(&job.model)?;
        self.quote_with(job, &schema)
    }

    fn quote_with(&self, job: &Job, schema: &ModelInfo) -> Result<f64> {
        let command = job_args("cost", job, &schema.params)?;
        let output = self.run(&command, REQUEST_TIMEOUT, None)?
            .context("Higgsfield price check timed out; no job was created")?;
        let value = decode(output)?;
        let credits = value.get("credits").and_then(Value::as_f64)
            .context("Higgsfield did not quote credits; VeeCut cannot create an unpriced job")?;
        ensure!(credits.is_finite() && credits >= 0.0, "Higgsfield sent an invalid credit quote");
        Ok(credits)
    }

    fn json(&self, argv: &[&str], timeout: Duration) -> Result<Value> {
        let mut argv = args(argv);
        argv.push("--json".into());
        decode(self.run(&argv, timeout, None)?.context("Higgsfield did not answer in time")?)
    }

    fn run(&self, argv: &[OsString], timeout: Duration, stop: Option<&Stop>) -> Result<Option<Output>> {
        ensure!(!self.blocked_shim,
            "Higgsfield's npm launcher has no native vendor binary. Reinstall @higgsfield/cli or set VEECUT_HIGGSFIELD to the native executable; VeeCut will not run cmd.exe.");
        if stop.is_some_and(Stop::is_stopped) {
            return Ok(None);
        }
        let mut child = self.command().args(argv).stdin(Stdio::null())
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
            .context("could not start the Higgsfield CLI; check its installation")?;
        let stdout = child.stdout.take().context("Higgsfield stdout is unavailable")?;
        let stderr = child.stderr.take().context("Higgsfield stderr is unavailable")?;
        let out = thread::spawn(move || capture(stdout));
        let err = thread::spawn(move || capture(stderr));
        let start = Instant::now();
        let mut stopped = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {},
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error).context("could not wait for Higgsfield");
                }
            }
            if start.elapsed() >= timeout || stop.is_some_and(Stop::is_stopped) {
                stopped = true;
                let _ = child.kill();
                break child.wait().context("could not stop waiting for Higgsfield")?;
            }
            thread::sleep(Duration::from_millis(25));
        };
        let stdout = out.join().map_err(|_| anyhow!("Higgsfield output reader failed"))??;
        let stderr = err.join().map_err(|_| anyhow!("Higgsfield error reader failed"))??;
        Ok((!stopped).then_some(Output { status, stdout, stderr }))
    }
}

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn private_env(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    !name.starts_with("HIGGSFIELD_") && ["_API_KEY", "_TOKEN", "_SECRET", "_PASSWORD"]
        .iter().any(|suffix| name.ends_with(suffix))
}

fn capture(mut reader: impl Read) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut bytes = [0; 8192];
    loop {
        let n = reader.read(&mut bytes)?;
        if n == 0 { break; }
        if output.len() < 4 * 1024 * 1024 {
            output.extend_from_slice(&bytes[..n]);
        }
    }
    Ok(output)
}

/// Only the error line and hint reach the UI. Account JSON and sensitive lines never do.
pub fn safe_error(stderr: &str) -> String {
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[^\s<>\"']+@[^\s<>\"']+"#).unwrap());
    let clean = |line: &str| {
        let lower = line.to_ascii_lowercase();
        if ["token", "secret", "password", "authorization", "bearer", "api_key", "email", "eyj"]
            .iter().any(|word| lower.contains(word)) || line.contains('{') {
            return "Higgsfield could not complete this request (private details omitted).".to_string();
        }
        EMAIL.replace_all(line, "[private]").chars()
            .filter(|c| !c.is_control()).take(400).collect()
    };
    let error = stderr.lines().map(str::trim).find(|line| line.starts_with("Error:") || line.starts_with("error:"));
    let hint = stderr.lines().map(str::trim).find(|line| line.starts_with("Hint:"));
    let mut message = error.map(clean).unwrap_or_else(|| "Higgsfield could not complete this request; check again.".into());
    if let Some(hint) = hint { message.push('\n'); message.push_str(&clean(hint)); }
    message
}

fn decode(output: Output) -> Result<Value> {
    ensure!(output.status.success(), "{}", safe_error(&String::from_utf8_lossy(&output.stderr)));
    if output.stdout.iter().all(u8::is_ascii_whitespace) { return Ok(Value::Null); }
    serde_json::from_slice(&output.stdout).context("Higgsfield sent an unreadable response")
}

fn identifier(value: &str, what: &str) -> Result<()> {
    ensure!(!value.is_empty() && value.len() <= 100 && value.bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') && !value.starts_with('-'),
        "invalid Higgsfield {what}");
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
    let selected = model.unwrap_or(match media { Media::Image => IMAGE_MODEL, Media::Video => VIDEO_MODEL });
    let models = hf.models(media)?;
    ensure!(models.iter().any(|m| m.id == selected),
        "Higgsfield model {selected} is not available. Current models: {}",
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", "));
    let schema = hf.model(selected)?;
    ensure!(schema.media == media, "Higgsfield model does not generate the selected media kind");
    if selected == VIDEO_MODEL {
        for (key, value) in [("draft", "true"), ("duration", "5"), ("resolution", "720p")] {
            params.entry(key.into()).or_insert_with(|| value.into());
        }
        if start_image.is_some() { params.entry("mode".into()).or_insert_with(|| "omni_reference".into()); }
    }
    if let Some(canvas) = canvas
        && let Some(aspect) = schema.params.iter().find(|p| p.name == "aspect_ratio")
        && !params.contains_key("aspect_ratio")
    {
        let target = f64::from(canvas.width) / f64::from(canvas.height);
        if let Some(nearest) = aspect.choices.iter().filter_map(Value::as_str)
            .filter_map(|s| { let (w,h) = s.split_once(':')?; Some((s,w.parse::<f64>().ok()? / h.parse::<f64>().ok()?)) })
            .filter(|(_, ratio)| ratio.is_finite() && *ratio > 0.0)
            .min_by(|(_,a),(_,b)| (a / target).ln().abs().total_cmp(&(b / target).ln().abs()))
        { params.insert("aspect_ratio".into(), nearest.0.into()); }
    }
    let job = Job { model: selected.into(), prompt: prompt.into(), start_image, params, project: None };
    job_args("cost", &job, &schema.params)?;
    Ok(job)
}

fn job_args(action: &str, job: &Job, schema: &[Param]) -> Result<Vec<OsString>> {
    identifier(&job.model, "model")?;
    ensure!(!job.prompt.trim().is_empty(), "write a prompt before checking the price");
    ensure!(!job.prompt.contains('\0'), "the prompt contains a null character");
    let mut command = args(&["generate", action, &job.model, "--prompt"]);
    command.push(job.prompt.clone().into());
    if let Some(path) = &job.start_image {
        media_file(path)?;
        let param = ["start_image", "image", "image_references"].iter()
            .find(|name| schema.iter().any(|p| p.name == **name))
            .context("this model does not accept a start image; choose another model")?;
        command.push(format!("--{}", param.replace('_', "-")).into());
        command.push(fs::canonicalize(path)?.into_os_string());
    }
    for (name, value) in &job.params {
        identifier(name, "parameter name")?;
        let param = schema.iter().find(|p| p.name == *name)
            .with_context(|| format!("Higgsfield model has no parameter {name}"))?;
        ensure!(!["prompt", "json", "wait", "timeout", "quiet", "workspace", "config"].contains(&name.as_str())
            && !["image", "video", "audio", "file", "path", "reference", "items", "url"].iter().any(|part| name.contains(part))
            && !param.kind.contains("array") && !param.kind.contains("object")
            && !value.starts_with('@') && !value.contains('\0'),
            "parameter {name} cannot read or upload files; use the start image field (uploaded to Higgsfield)");
        let scalar = if param.kind.starts_with("boolean") {
            Value::Bool(value.parse().with_context(|| format!("{name} must be true or false"))?)
        } else if param.kind.starts_with("integer") {
            Value::from(value.parse::<i64>().with_context(|| format!("{name} must be an integer"))?)
        } else if param.kind.starts_with("number") {
            let number: f64 = value.parse().with_context(|| format!("{name} must be a number"))?;
            ensure!(number.is_finite(), "{name} must be a finite number");
            Value::from(number)
        } else { Value::String(value.clone()) };
        ensure!(param.choices.is_empty() || param.choices.contains(&scalar), "{name} is not one of this model's choices");
        ensure!(name != "batch_size" || value == "1", "VeeCut generates one result at a time; batch_size must be 1");
        command.push(format!("--{}", name.replace('_', "-")).into());
        command.push(value.into());
    }
    command.push("--json".into());
    Ok(command)
}

fn media_file(path: &Path) -> Result<MediaKind> {
    let mut file = fs::File::open(path).with_context(|| format!("reading start image {}", path.display()))?;
    ensure!(file.metadata()?.is_file(), "the start image must be a picture or video file");
    let mut head = [0; 16];
    let read = file.read(&mut head)?;
    footage::sniff(&head[..read]).map(|(_, kind)| kind)
        .context("the start image must be a picture or video, not a document")
}

/// MCP checks before quoting: a price check also uploads the start image.
pub fn confined_image(ws: &Workspace, path: &Path) -> Result<PathBuf> {
    let path = if path.is_absolute() { path.to_path_buf() } else { ws.root.join(path) };
    let path = fs::canonicalize(path).context("the start image does not exist")?;
    let root = fs::canonicalize(&ws.root)?;
    ensure!(path.starts_with(root), "the start image must be inside the workspace; symlink escapes are refused");
    media_file(&path)?;
    Ok(path)
}

#[derive(Serialize, Deserialize)]
struct Spend {
    created_at: String,
    job_id: String,
    model: String,
    credits: f64,
    workspace: PathBuf,
}

fn read_spend(home: &Path) -> Result<f64> {
    let path = home.join(LEDGER);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0.0),
        Err(e) => return Err(e).context("cannot read the Higgsfield spend ledger; no job will be created"),
    };
    let since = Utc::now() - chrono::Duration::hours(24);
    let mut total = 0.0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let spend: Spend = serde_json::from_str(line).context("Higgsfield spend ledger is damaged; no job will be created")?;
        ensure!(spend.credits.is_finite() && spend.credits >= 0.0, "Higgsfield spend ledger has invalid credits");
        let time = DateTime::parse_from_rfc3339(&spend.created_at).context("Higgsfield spend ledger has an invalid date")?;
        if time >= since { total += spend.credits; }
    }
    Ok(total)
}

/// An unreadable ledger is treated as fully spent, never as zero credits.
pub fn spent_today(home: &Path) -> f64 {
    read_spend(home).unwrap_or(f64::INFINITY)
}

fn check_limits(quote: f64, accepted: f64, spent: f64, limits: &Limits) -> Result<()> {
    ensure!(accepted.is_finite() && accepted >= 0.0, "accepted credits must be a finite, non-negative number");
    ensure!(limits.per_job.is_finite() && limits.per_job >= 0.0 && limits.per_day.is_finite() && limits.per_day >= 0.0,
        "Higgsfield limits must be finite, non-negative numbers; change Studio's Generate settings or [higgsfield] in {}", config::Config::path().display());
    let settings = || format!("change Studio's Generate settings or [higgsfield] in {}", config::Config::path().display());
    ensure!(quote <= limits.per_job,
        "{quote} credits exceeds max_credits_per_job = {}; {}", limits.per_job, settings());
    ensure!(spent + quote <= limits.per_day,
        "{spent} credits spent in the last 24 h + {quote} credits exceeds max_credits_per_day = {}; {}", limits.per_day, settings());
    ensure!((quote - accepted).abs() <= 0.01 + f64::EPSILON,
        "the price changed to {quote} credits (you accepted {accepted}); check the price and approve again");
    Ok(())
}

pub fn jobs(ws: &Workspace) -> Result<Vec<JobRecord>> {
    let path = ws.root.join(".veecut").join(JOBS);
    match fs::read(&path) {
        Ok(bytes) => {
            let mut records: Vec<JobRecord> = serde_json::from_slice(&bytes)
                .context("Higgsfield job history is unreadable; keep it and repair it before generating")?;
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
    } else { records.push(record.clone()); }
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
    ensure!(!stop.is_stopped(), "generation cancelled before creating a job");
    let home = config::home();
    fs::create_dir_all(&home)?;
    // ponytail: serialize creation across workspaces; waiting/downloads release this lock.
    let spend_lock = fsutil::lock(&home.join("higgsfield-spend.lock"))?
        .context("Higgsfield spend control requires file locking on this filesystem")?;
    let info = hf.model(&job.model)?;
    progress("Checking the current price");
    let quote = hf.quote_with(job, &info)?;
    check_limits(quote, accepted, read_spend(&home)?, limits)?;
    let argv = job_args("create", job, &info.params)?;
    let history = ws.root.join(".veecut");
    fs::create_dir_all(&history)?;
    let existing = jobs(ws)?;
    if !history.join(JOBS).exists() {
        fsutil::write_atomic(&history.join(JOBS), &serde_json::to_vec_pretty(&existing)?)?;
    }
    fsutil::ensure_writable(&history.join(JOBS))?;
    let mut ledger = OpenOptions::new().create(true).append(true).open(home.join(LEDGER))
        .context("cannot write the Higgsfield spend ledger; no job was created")?;
    ensure!(!stop.is_stopped(), "generation cancelled before creating a job");
    progress("Creating a Higgsfield job");
    // Do not cancel creation after sending it: first recover and persist the server's job id.
    let output = hf.run(&argv, REQUEST_TIMEOUT, None)?
        .context("Higgsfield creation timed out. The job may exist; check `higgsfield generate list` before creating another")?;
    let value = decode(output)?;
    let ids: Vec<String> = serde_json::from_value(value)
        .context("Higgsfield did not return job ids; check `higgsfield generate list` before creating another")?;
    ensure!(!ids.is_empty(), "Higgsfield returned no job id; check `higgsfield generate list` before creating another");
    let time = Utc::now().to_rfc3339();
    // Usually one id (batch_size is 1). Keep every id if a model nevertheless returns more.
    for id in &ids {
        identifier(id, "job id")?;
        let record = JobRecord {
            job_id: id.clone(), model: job.model.clone(), prompt: job.prompt.clone(),
            params: job.params.clone(), credits: quote / ids.len() as f64,
            created_at: time.clone(), project: job.project.clone(), status: "pending".into(),
            path: None, media: info.media, display_name: info.display_name.clone(),
        };
        record_job(ws, &record).with_context(|| format!("job {id} exists but its history could not be saved; do not create it again"))?;
        let spend = Spend { created_at: time.clone(), job_id: id.clone(), model: job.model.clone(),
            credits: record.credits, workspace: ws.root.clone() };
        let mut line = serde_json::to_vec(&spend)?;
        line.push(b'\n');
        ledger.write_all(&line).and_then(|_| ledger.sync_all())
            .with_context(|| format!("job {id} exists but its spend could not be saved; do not create another job"))?;
    }
    drop(spend_lock);
    resume(ws, hf, &ids[0], wait, stop, progress)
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
    let mut record = jobs(ws)?.into_iter().find(|j| j.job_id == job_id)
        .context("this Higgsfield job is not in the workspace's history")?;
    let done = |path| Outcome::Done(Generated { path, job_id: job_id.into(), credits: record.credits, media: record.media });
    if let Some(path) = &record.path
        && path.is_file() && footage::source_for(path)?.is_some()
        && crate::media::probe(path).is_ok()
    { return Ok(done(path.clone())); }
    if stop.is_stopped() || wait.is_zero() {
        return Ok(Outcome::Running { job_id: job_id.into() });
    }
    progress(&format!("Waiting for Higgsfield job {job_id}"));
    let timeout = format!("{}s", wait.as_secs_f64().max(0.001));
    let argv = args(&["generate", "wait", job_id, "--json", "--quiet", "--timeout", &timeout]);
    let Some(output) = hf.run(&argv, wait, Some(stop))? else {
        return Ok(Outcome::Running { job_id: job_id.into() });
    };
    let value = if output.status.success() { decode(output)? } else {
        // `wait` can time out just before our clock does. A bounded read tells timeout from failure.
        match hf.json(&["generate", "get", job_id], CHECK_TIMEOUT) {
            Ok(value) => value,
            Err(_) => return Err(anyhow!("{}\nJob {job_id} remains resumable.", safe_error(&String::from_utf8_lossy(&output.stderr)))),
        }
    };
    let status = value.get("status").and_then(Value::as_str).context("Higgsfield job response has no status")?;
    if matches!(status, "failed" | "cancelled" | "canceled" | "error") {
        record.status = status.into();
        record_job(ws, &record)?;
        bail!("Higgsfield job {job_id} {status}; check the job in Higgsfield before creating another");
    }
    if status != "completed" {
        return Ok(Outcome::Running { job_id: job_id.into() });
    }
    let url = value.get("result_url").and_then(Value::as_str)
        .filter(|url| !url.is_empty()).context("Higgsfield completed the job without a downloadable result URL")?;
    progress("Downloading AI-generated media");
    let source = Source {
        url: format!("https://higgsfield.ai/?job_id={job_id}"),
        title: format!("{} (AI-generated)", record.display_name),
        license: LICENSE.into(), provider: "higgsfield".into(),
        credit: Some(format!("AI-generated with Higgsfield. Job {job_id}. Prompt: {}", record.prompt)),
        retrieved: record.created_at.chars().take(10).collect(),
        ..Source::default()
    };
    let _download_lock = fsutil::lock(&ws.root.join(".veecut/higgsfield-download.lock"))?
        .context("Higgsfield downloads require file locking on this filesystem")?;
    let path = footage::fetch_generated(ws, job_id, url, record.media.into(), &source)?;
    record.status = "completed".into();
    record.path = Some(path.clone());
    record_job(ws, &record)?;
    Ok(Outcome::Done(Generated { path, job_id: job_id.into(), credits: record.credits, media: record.media }))
}

/// Imports through the shared asset reader, then commits validated ops. None imports only.
pub fn import(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    generated: &Generated,
    at: Option<f64>,
) -> Result<String> {
    if let Some(at) = at { ensure!(at.is_finite() && at >= 0.0, "B-roll time must be finite and non-negative"); }
    let file = fs::canonicalize(&generated.path)?;
    let known = project.assets.iter().find(|a| fs::canonicalize(project_dir.join(&a.path)).ok().as_ref() == Some(&file))
        .map(|a| a.id.clone());
    let mut staged = project.clone();
    let id = match known {
        Some(id) => id,
        None => {
            let id = ws.add_asset(&mut staged, project_dir, &file, AssetRole::Broll)?;
            let changes = [
                Op::Set { path: "/assets".into(), value: serde_json::to_value(&staged.assets)? },
                Op::Set { path: "/sources".into(), value: serde_json::to_value(&staged.sources)? },
            ];
            staged = project.clone();
            ops::apply_all(&mut staged, &changes)?;
            id
        }
    };
    if let Some(at) = at {
        ops::apply(&mut staged, &Op::AddClip {
            asset: id.clone(), track: None, start: Some(at), index: None, src_in: 0.0,
            duration: None, frame: None, volume: None, duck: None,
        })?;
    }
    *project = staged;
    Ok(id)
}

#[cfg(test)]
mod tests;
