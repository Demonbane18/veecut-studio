//! Word-level transcription: Groq's free Whisper API or local whisper.cpp.

mod groq;
#[cfg(feature = "whisper")]
mod isolated;
mod local;
#[cfg(feature = "whisper")]
mod marks;

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::analyze;
use crate::generate::Stop;
use crate::media;
use crate::transcript::Transcript;

#[cfg(feature = "whisper")]
pub use isolated::serve_speech_model;
/// Without whisper.cpp there is no speech model to run.
#[cfg(not(feature = "whisper"))]
pub fn serve_speech_model() {}

/// Who turns speech into words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// Groq's Whisper API with the user's free key (`GROQ_API_KEY`). Uploads the audio.
    Groq,
    /// whisper.cpp on this computer; the model downloads to `~/.veecut/models` on first use.
    Local,
}

/// The error when a recording has sound but nobody speaks in it.
#[derive(Debug)]
pub struct NoSpeech(PathBuf);

impl std::fmt::Display for NoSpeech {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no speech was found in {}", self.0.display())
    }
}

impl std::error::Error for NoSpeech {}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscribeOptions {
    /// None picks Groq when `GROQ_API_KEY` is set, else local.
    #[serde(default)]
    pub provider: Option<Provider>,
    /// ISO 639-1 code such as `en` or `tl` (Tagalog and Taglish); None or `auto` detects it.
    #[serde(default)]
    pub language: Option<String>,
    /// Groq: `whisper-large-v3` (default) or `whisper-large-v3-turbo`. Local: `large-v3-turbo`
    /// (default), `base`, `small` or `medium`. A name meant for the other provider is ignored.
    #[serde(default)]
    pub model: Option<String>,
    /// Disable GPU acceleration for local transcription.
    #[serde(default)]
    pub cpu_only: bool,
}

/// Transcribes the speech in `media` with word times in source seconds.
/// Auto provider: Groq when GROQ_API_KEY is set, else local whisper.cpp (model downloaded to ~/.veecut/models on first use).
/// `cancel` ends that download, and is checked once more before the local model starts.
pub fn transcribe(
    media: &Path,
    asset_id: &str,
    opts: &TranscribeOptions,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<Transcript> {
    let info = media::probe(media)?;
    if !info.has_audio {
        bail!("{} has no audio to transcribe", media.display());
    }
    let language = opts
        .language
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("auto"));
    let model = opts
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let (provider, cpu_only) = resolved_mode(opts);
    let mut transcript = match provider {
        Provider::Groq => groq::transcribe(
            media,
            info.duration,
            model.filter(|m| m.starts_with("whisper-")),
            language,
            progress,
        )?,
        Provider::Local => local::transcribe(
            media,
            model.map(|m| m.trim_start_matches("whisper-")),
            language,
            cpu_only,
            progress,
            cancel,
        )?,
    };
    for word in &mut transcript.words {
        word.end = word.end.min(word.start + analyze::longest_word(&word.text));
    }
    transcript.asset = asset_id.to_string();
    transcript.duration = transcript.duration.max(info.duration);
    if transcript.words.is_empty() {
        return Err(NoSpeech(media.to_owned()).into());
    }
    Ok(transcript)
}

/// Bytes [`transcribe`] with `opts` downloads before it can listen: the speech model, the first
/// time. `None` when it is here, or when Groq listens.
pub fn download_size(opts: &TranscribeOptions) -> Option<u64> {
    let (provider, _) = resolved_mode(opts);
    (provider == Provider::Local)
        .then(|| local::missing(opts.model.as_deref()))
        .flatten()
}

/// The bytes [`fetch_model`] would download before [`transcribe_if_ready`] can listen. `None` when
/// a model is here.
pub fn model_size() -> Option<u64> {
    let wanted = crate::config::Config::load().ok()?.transcribe.local_model;
    match local::present(&wanted) {
        Some(_) => None,
        None => local::missing(Some(&wanted)),
    }
}

/// Downloads the speech model that listens on this computer, unless it is here.
pub fn fetch_model(progress: &mut dyn FnMut(&str), cancel: &Stop) -> Result<()> {
    let wanted = crate::config::Config::load()?.transcribe.local_model;
    local::fetch(Some(&wanted), progress, cancel)
}

/// [`transcribe`] on this computer with a speech model that is already here: it downloads nothing
/// and sends nothing. `None` when there is no such model.
pub fn transcribe_if_ready(
    media: &Path,
    language: &str,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<Option<Transcript>> {
    let wanted = crate::config::Config::load()?.transcribe.local_model;
    let Some(model) = local::present(&wanted) else {
        return Ok(None);
    };
    let opts = TranscribeOptions {
        provider: Some(Provider::Local),
        language: Some(language.into()),
        model: Some(model.into()),
        ..Default::default()
    };
    transcribe(media, "", &opts, progress, cancel).map(Some)
}

/// Whether speech in `language` can be written down: one of Whisper's codes, here and at Groq.
pub(crate) fn hears(language: &str) -> bool {
    const CODES: &str = "af am ar as az ba be bg bn bo br bs ca cs cy da de el en es et eu fa fi fo fr \
         gl gu ha haw he hi hr ht hu hy id is it ja jw ka kk km kn ko la lb ln lo lt lv mg mi mk ml mn \
         mr ms mt my ne nl nn no oc pa pl ps pt ro ru sa sd si sk sl sn so sq sr su sv sw ta te tg th tk \
         tl tr tt uk ur uz vi yi yo yue zh";
    CODES.split_whitespace().any(|code| code == language)
}

pub(crate) fn resolved_mode(opts: &TranscribeOptions) -> (Provider, bool) {
    let (provider, cpu_only) = execution_mode(
        opts,
        std::env::var_os("VEECUT_LOCAL_CPU_ONLY").is_some_and(|value| value == "1"),
    );
    // Codex's seatbelt denies the Metal device; whisper.cpp crashes trying to use it.
    (
        provider,
        cpu_only || std::env::var_os("CODEX_SANDBOX").is_some(),
    )
}

/// The evaluation process can force local CPU execution for inherited CLI/MCP children.
fn execution_mode(opts: &TranscribeOptions, force_local_cpu: bool) -> (Provider, bool) {
    if force_local_cpu {
        (Provider::Local, true)
    } else {
        (opts.provider.unwrap_or_else(auto_provider), opts.cpu_only)
    }
}

/// Groq only for a key the person gave VeeCut. A `GROQ_API_KEY` that is just in the environment
/// belongs to some other program, and Groq gets the recording's sound.
fn auto_provider() -> Provider {
    if crate::config::given_key(groq::KEY).is_some() {
        Provider::Groq
    } else {
        Provider::Local
    }
}

/// The name of the key that lets VeeCut transcribe with Groq, for [`crate::config::save_key`].
pub const GROQ_KEY: &str = groq::KEY;

/// Whether Groq accepts `key`; an error when Groq cannot be reached. Sends no audio.
pub fn check_groq_key(key: &str) -> Result<bool> {
    groq::check_key(key.trim())
}

/// One line per provider: ready, or what is missing.
pub fn status() -> Vec<String> {
    let auto = auto_provider();
    let mark = |p: Provider| if p == auto { " (used by default)" } else { "" };
    let ffmpeg = media::ffmpeg().err().map(|e| format!(" but {e}"));
    let groq = match groq::api_key() {
        Some(_) if auto == Provider::Local => "groq: not used (GROQ_API_KEY is in your environment; put it in the workspace .env if VeeCut may send recordings' sound to Groq)".to_string(),
        Some(_) => format!("groq: ready (GROQ_API_KEY is set; uploads audio to Groq){}", ffmpeg.as_deref().unwrap_or("")),
        None => "groq: GROQ_API_KEY is not set; get a free key at https://console.groq.com/keys and put GROQ_API_KEY=... in the workspace .env".to_string(),
    };
    vec![
        groq + mark(Provider::Groq),
        local::status() + ffmpeg.as_deref().unwrap_or("") + mark(Provider::Local),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_only_is_explicit_and_old_options_keep_the_default() {
        let old: TranscribeOptions = serde_json::from_str(r#"{"provider":"local"}"#).unwrap();
        assert!(!old.cpu_only);
        let cpu: TranscribeOptions =
            serde_json::from_str(r#"{"provider":"local","cpu_only":true}"#).unwrap();
        assert!(cpu.cpu_only);
        assert_eq!(cpu.provider, Some(Provider::Local));
    }

    #[test]
    fn evaluation_override_never_selects_groq() {
        let opts = TranscribeOptions {
            provider: Some(Provider::Groq),
            ..Default::default()
        };
        assert_eq!(execution_mode(&opts, true), (Provider::Local, true));
        assert_eq!(execution_mode(&opts, false), (Provider::Groq, false));
    }
}
