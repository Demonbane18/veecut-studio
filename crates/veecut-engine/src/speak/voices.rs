//! The voices to choose from, and the files they need on this computer.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

use super::text::LANGUAGES;
use super::{higgsfield, my_voice, zonos};
use crate::config;
use crate::download::{Pinned, ensure_file};
use crate::fix::{Fix, Stuck};
use crate::generate::{Stop, TheirVoice};

/// What makes the sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    /// English, on this computer.
    Phonon,
    /// Filipino, English and seven more languages, on this computer.
    Zonos,
    /// Google, with the person's own key. It gets the script.
    Gemini,
    /// ElevenLabs, with the person's own key. It gets the script.
    ElevenLabs,
    /// Higgsfield, for credits of the person's account. It gets the script.
    Higgsfield,
}

impl Engine {
    /// The name in a voice's id.
    fn name(self) -> &'static str {
        match self {
            Engine::Phonon => "phonon",
            Engine::Zonos => "zonos",
            Engine::Gemini => "gemini",
            Engine::ElevenLabs => "elevenlabs",
            Engine::Higgsfield => "higgsfield",
        }
    }

    /// It runs on this computer. Any other one gets the script and may cost something.
    pub fn is_free(self) -> bool {
        self.company().is_none()
    }

    /// The setting that holds the person's key, for a voice that needs one.
    pub fn key(self) -> Option<&'static str> {
        match self {
            Engine::Phonon | Engine::Zonos | Engine::Higgsfield => None,
            Engine::Gemini => Some("GEMINI_VOICE_KEY"),
            Engine::ElevenLabs => Some("ELEVENLABS_API_KEY"),
        }
    }

    /// Who gets the script, for a voice that is not on this computer.
    pub fn company(self) -> Option<&'static str> {
        match self {
            Engine::Phonon | Engine::Zonos => None,
            Engine::Gemini => Some("Google"),
            Engine::ElevenLabs => Some("ElevenLabs"),
            Engine::Higgsfield => Some("Higgsfield"),
        }
    }

    fn languages(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Engine::Phonon => &LANGUAGES[..1],
            _ => &LANGUAGES,
        }
    }

    /// What the maker asks of a video that is published with the voice.
    fn credit(self) -> Option<&'static str> {
        match self {
            Engine::ElevenLabs => {
                Some("On ElevenLabs' free plan: credit elevenlabs.io, and no commercial use")
            }
            _ => None,
        }
    }
}

/// Whether a voice can speak now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ready,
    /// After one download of this size, which every voice of its engine shares.
    Download {
        bytes: u64,
    },
    /// After the person saved their key under this name.
    NeedsKey {
        name: &'static str,
    },
}

/// A voice as the person sees it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Voice {
    /// Stays the same between versions: "zonos/ximena".
    pub id: String,
    /// "Ximena"; a voice of Higgsfield can have the name of one that VeeCut has.
    pub name: String,
    /// How it sounds, in a few words.
    pub about: &'static str,
    pub engine: Engine,
    /// "Filipino", "English"
    pub languages: Vec<&'static str>,
    pub state: State,
    /// What a published video owes the maker. `None` when it owes nothing.
    pub credit: Option<&'static str>,
}

/// A few seconds of a voice, to choose it by ear before anything is downloaded.
#[derive(Clone, Debug, PartialEq)]
pub enum Sample {
    /// An Ogg file that comes with VeeCut.
    Bundled(&'static [u8]),
    /// The recording the person made of their own voice.
    File(PathBuf),
}

impl Voice {
    /// How it sounds. One of a company has none: hearing it would cost something.
    pub fn sample(&self) -> Option<Sample> {
        if self.name == MY_VOICE {
            return my_voice().map(Sample::File);
        }
        let own = SAMPLES.iter().find(|sample| sample.0 == self.id);
        own.map(|sample| Sample::Bundled(sample.1))
    }
}

/// The name of the person's own voice in the list.
const MY_VOICE: &str = "My voice";
/// Whose recording comes with the Filipino voice.
const TALA: &str = "Tala";

/// A voice in the catalogue.
struct Entry {
    engine: Engine,
    name: &'static str,
    /// The engine's own name for it.
    inner: &'static str,
    /// The language it was recorded in.
    language: &'static str,
    about: &'static str,
}

const fn entry(
    engine: Engine,
    name: &'static str,
    inner: &'static str,
    language: &'static str,
    about: &'static str,
) -> Entry {
    Entry {
        engine,
        name,
        inner,
        language,
        about,
    }
}

/// The first voice of a language is the one it gets when nobody chose. The order of the ones that
/// speak Filipino is by how well a speech model understood twenty Filipino and Taglish lines.
#[rustfmt::skip]
const CATALOGUE: &[Entry] = &[
    entry(Engine::Phonon, "Harper", "4SZHfMpw-p46Ywgs", "en", "Woman, confident and friendly"),
    entry(Engine::Phonon, "Zoey", "NbpkqMVS3CJeq2j8", "en", "Young woman, playful"),
    entry(Engine::Phonon, "Delia", "nGzMHMPAWGaJFHOo", "en", "Woman, low and sincere"),
    entry(Engine::Phonon, "Everly", "vjFyp2BcCyTlUmYb", "en", "Woman, soft and relaxed"),
    entry(Engine::Phonon, "Easton", "LMDIYE0Oa377Qh6Z", "en", "Young man, punchy"),
    entry(Engine::Phonon, "Miles", "d9XCyhjo4JhkHF1d", "en", "Young man, deep and decisive"),
    entry(Engine::Phonon, "Sterling", "6MFfc37kq0sBjBjy", "en", "Man, warm and theatrical"),
    entry(Engine::Phonon, "Maeve", "6PWnV0Nq4wu7RVBT", "en", "British woman, bright"),
    entry(Engine::Phonon, "Hugh", "YyKcxPG7iIgS3jsK", "en", "British man, soft and close"),
    entry(Engine::Phonon, "Old Mortlake", "lX3LavMNdlIbgEHH", "en", "Old man, raspy, for dark stories"),
    entry(Engine::Zonos, "Ximena", "Ximena_es_F_1", "es", "Woman, Spanish speaker"),
    entry(Engine::Zonos, "Rodrigo", "Rodrigo_es_M_1", "es", "Man, Spanish speaker"),
    entry(Engine::Zonos, "Ananya", "Ananya_hi_F_1", "hi", "Woman, Hindi speaker"),
    entry(Engine::Zonos, "Arjun", "Arjun_hi_M_1", "hi", "Man, Hindi speaker"),
    entry(Engine::Zonos, "Minjun", "Minjun_ko_M_1", "ko", "Man, Korean speaker"),
    entry(Engine::Zonos, "Meilin", "Meilin_zh-energetic_F_1", "zh", "Woman, lively, Chinese speaker"),
    entry(Engine::Zonos, "Thiago", "Thiago_pt_M_1", "pt", "Man, Portuguese speaker"),
    entry(Engine::Zonos, "Thaddeus", "Thaddeus_en-announcervoice_M_1", "en", "Man, announcer"),
    entry(Engine::Zonos, "Willow", "Willow_en-asrm_F_1", "en", "Woman, whispering"),
    entry(Engine::Zonos, TALA, "", "tl", "Woman, Filipino speaker"),
    entry(Engine::Gemini, "Kore", "Kore", "", "Firm"),
    entry(Engine::Gemini, "Puck", "Puck", "", "Upbeat"),
    entry(Engine::Gemini, "Charon", "Charon", "", "Informative"),
    entry(Engine::Gemini, "Zephyr", "Zephyr", "", "Bright"),
    entry(Engine::Gemini, "Fenrir", "Fenrir", "", "Excitable"),
    entry(Engine::Gemini, "Leda", "Leda", "", "Youthful"),
    entry(Engine::Gemini, "Algieba", "Algieba", "", "Smooth"),
    entry(Engine::Gemini, "Gacrux", "Gacrux", "", "Mature"),
    entry(Engine::Gemini, "Achird", "Achird", "", "Friendly"),
    entry(Engine::Gemini, "Sulafat", "Sulafat", "", "Warm"),
    entry(Engine::ElevenLabs, "Sarah", "EXAVITQu4vr4xnSDxMaL", "", "Woman, reassuring"),
    entry(Engine::ElevenLabs, "Laura", "FGY2WhTYpPnrIDTdsKH5", "", "Woman, lively"),
    entry(Engine::ElevenLabs, "Jessica", "cgSgspJ2msm6clMCkdW9", "", "Woman, playful"),
    entry(Engine::ElevenLabs, "Alice", "Xb7hH8MSUJpSbSDYk0k2", "", "British woman, clear"),
    entry(Engine::ElevenLabs, "Charlie", "IKne3meq5aSn9XLyUdCD", "", "Man, energetic"),
    entry(Engine::ElevenLabs, "George", "JBFqnCBsd6RMkjVDRZzb", "", "British man, storyteller"),
    entry(Engine::ElevenLabs, "Liam", "TX3LPaxmHKxFdv7VOQHJ", "", "Young man, energetic"),
    entry(Engine::ElevenLabs, "Brian", "nPczCjzI2devNBz1zQrb", "", "Man, deep"),
    entry(Engine::ElevenLabs, "Bill", "pqHfZKP75CvOlQylNhV4", "", "Older man, wise"),
];

/// Each voice that runs on this computer saying hello, by its id. `scripts/voice-samples.sh` made
/// them.
#[rustfmt::skip]
const SAMPLES: &[(&str, &[u8])] = &[
    ("phonon/harper", include_bytes!("../../assets/voices/harper.ogg")),
    ("phonon/zoey", include_bytes!("../../assets/voices/zoey.ogg")),
    ("phonon/delia", include_bytes!("../../assets/voices/delia.ogg")),
    ("phonon/everly", include_bytes!("../../assets/voices/everly.ogg")),
    ("phonon/easton", include_bytes!("../../assets/voices/easton.ogg")),
    ("phonon/miles", include_bytes!("../../assets/voices/miles.ogg")),
    ("phonon/sterling", include_bytes!("../../assets/voices/sterling.ogg")),
    ("phonon/maeve", include_bytes!("../../assets/voices/maeve.ogg")),
    ("phonon/hugh", include_bytes!("../../assets/voices/hugh.ogg")),
    ("phonon/old-mortlake", include_bytes!("../../assets/voices/old-mortlake.ogg")),
    ("zonos/ximena", include_bytes!("../../assets/voices/ximena.ogg")),
    ("zonos/rodrigo", include_bytes!("../../assets/voices/rodrigo.ogg")),
    ("zonos/ananya", include_bytes!("../../assets/voices/ananya.ogg")),
    ("zonos/arjun", include_bytes!("../../assets/voices/arjun.ogg")),
    ("zonos/minjun", include_bytes!("../../assets/voices/minjun.ogg")),
    ("zonos/meilin", include_bytes!("../../assets/voices/meilin.ogg")),
    ("zonos/thiago", include_bytes!("../../assets/voices/thiago.ogg")),
    ("zonos/thaddeus", include_bytes!("../../assets/voices/thaddeus.ogg")),
    ("zonos/willow", include_bytes!("../../assets/voices/willow.ogg")),
    ("zonos/tala", include_bytes!("../../assets/voices/tala.ogg")),
];

/// A voice with what its engine needs to speak in it.
pub(super) struct Chosen {
    pub voice: Voice,
    /// The engine's own name for it; empty for one that is a recording.
    pub inner: &'static str,
    /// The recording it is made from.
    pub sample: Option<PathBuf>,
    /// What Higgsfield knows it by.
    pub theirs: Option<TheirVoice>,
}

/// Every voice this computer can use, the best for each engine first. The person's own voice is
/// among them once they saved it.
pub fn voices() -> Vec<Voice> {
    all().into_iter().map(|chosen| chosen.voice).collect()
}

pub(super) fn named(name: &str) -> Option<Voice> {
    let mut all = all();
    let at = find(&all, name).ok()?;
    Some(all.swap_remove(at).voice)
}

fn all() -> Vec<Chosen> {
    let state = |engine: Engine| match engine.key() {
        Some(name) if config::given_key(name).is_none() => State::NeedsKey { name },
        Some(_) => State::Ready,
        None => match missing(engine) {
            0 => State::Ready,
            bytes => State::Download { bytes },
        },
    };
    let states = [
        Engine::Phonon,
        Engine::Zonos,
        Engine::Gemini,
        Engine::ElevenLabs,
        Engine::Higgsfield,
    ]
    .map(|engine| (engine, state(engine)));
    let voice = |engine: Engine, name: &str, about| Voice {
        id: format!(
            "{}/{}",
            engine.name(),
            name.to_lowercase().replace(' ', "-")
        ),
        name: name.into(),
        about,
        engine,
        languages: engine.languages().iter().map(|l| l.1).collect(),
        state: states
            .iter()
            .find(|s| s.0 == engine)
            .expect("every engine has a state")
            .1,
        credit: engine.credit(),
    };
    let mut out: Vec<Chosen> = CATALOGUE
        .iter()
        .map(|entry| Chosen {
            voice: voice(entry.engine, entry.name, entry.about),
            inner: entry.inner,
            sample: (entry.name == TALA).then(|| zonos_dir().join(SAMPLE.file)),
            theirs: None,
        })
        .collect();
    if let Some(recording) = my_voice() {
        out.push(Chosen {
            voice: voice(Engine::Zonos, MY_VOICE, "Your own voice"),
            inner: "",
            sample: Some(recording),
            theirs: None,
        });
    }
    // Last, so that a name both have means the free one.
    out.extend(higgsfield::known().into_iter().map(|theirs| {
        let copied = theirs.voice_type != "preset";
        Chosen {
            voice: voice(
                Engine::Higgsfield,
                &theirs.name,
                if copied {
                    "A voice you copied there"
                } else {
                    ""
                },
            ),
            inner: "",
            sample: None,
            theirs: Some(theirs),
        }
    }));
    if program().is_none() {
        out.retain(|chosen| chosen.voice.engine != Engine::Zonos);
    }
    out
}

/// The voice with this name or id, else the saved one, else the best one for the language.
pub(super) fn choose(name: Option<&str>, language: &str) -> Result<Chosen> {
    let mut all = all();
    let speaks = language_name(language);
    let fits = |chosen: &Chosen| chosen.voice.languages.contains(&speaks);
    if let Some(name) = name {
        let chosen = all.swap_remove(find(&all, name)?);
        ensure!(
            fits(&chosen),
            "{} speaks {} and this script is in {speaks}; choose another voice",
            chosen.voice.name,
            chosen.voice.languages.join(", "),
        );
        return Ok(chosen);
    }
    if let Some(saved) = config::Config::load()?.speak.voice {
        let at = find(&all, &saved)?;
        if fits(&all[at]) {
            return Ok(all.swap_remove(at));
        }
    }
    let at = best(&all, language)?;
    Ok(all.swap_remove(at))
}

/// The voice that a script in this language gets when nobody chose. It is free.
fn best(all: &[Chosen], language: &str) -> Result<usize> {
    // A voice that was recorded in the language, else the one that reads Filipino best. That is
    // not Tala, who leaves out a sentence now and then.
    let best = CATALOGUE
        .iter()
        .find(|e| e.language == language && e.name != TALA)
        .or_else(|| CATALOGUE.iter().find(|e| e.engine == Engine::Zonos))
        .expect("the catalogue has one");
    all.iter()
        .position(|chosen| chosen.voice.name == best.name)
        .with_context(|| {
            let speaks = language_name(language);
            format!("no voice that runs on this computer speaks {speaks}")
        })
}

/// Stops an agent before a voice of a service gets the script and charges the person for it.
/// Nothing shows that the person chose the voice an agent names.
pub(super) fn refuse_paid(voice: &Voice, language: &str) -> Result<()> {
    if voice.engine.is_free() {
        return Ok(());
    }
    let all = all();
    let free = match best(&all, language) {
        Ok(at) => format!("Use {}, which is free.", all[at].voice.name),
        Err(_) => "No free voice on this computer speaks this language.".into(),
    };
    let (name, file) = (&voice.name, config::Config::path());
    if voice.engine == Engine::Higgsfield {
        bail!(
            "{name} costs Higgsfield credits, which agents may not spend, so nothing was made. {free} Only the person can allow it, with agents_may_spend = true under [higgsfield] in {}, or have it read in Studio's Audio > AI voice.",
            file.display()
        );
    }
    bail!(
        "{name} is a voice of {:?}. It gets the script and may charge the person, so agents may not use it, and nothing was sent. {free} Only the person can allow it, with agents_may_pay = true under [voices] in {}.",
        voice.engine,
        file.display()
    )
}

fn find(all: &[Chosen], name: &str) -> Result<usize> {
    let wanted = name.trim().to_lowercase();
    let slug = wanted.replace(' ', "-").replacen(':', "/", 1);
    let found = all.iter().position(|Chosen { voice, .. }| {
        voice.name.to_lowercase() == wanted
            || voice.id == slug
            || voice.id.ends_with(&format!("/{slug}"))
    });
    match found {
        Some(at) => Ok(at),
        None if slug == "my-voice" => bail!(Stuck::new(
            "There is no recording of your voice yet.",
            Fix::RecordMyVoice
        )),
        None if higgsfield::is_meant(name) && !higgsfield::connected() => bail!(
            "Higgsfield is not connected. Connect it in Studio's Connections, or with `veecut connect higgsfield`."
        ),
        None => bail!(Stuck::new(
            format!("There is no voice named \"{name}\"."),
            Fix::PickVoice
        )),
    }
}

pub(super) fn language_name(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|l| l.0 == code)
        .map_or("another language", |l| l.1)
}

/// The voice is not on this computer yet, and nobody agreed to its download.
#[derive(Clone, Debug, PartialEq)]
pub struct NeedsDownload {
    pub voice: String,
    pub bytes: u64,
}

impl fmt::Display for NeedsDownload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} needs one download of about {}, and then works offline",
            self.voice,
            size(self.bytes)
        )
    }
}

impl std::error::Error for NeedsDownload {}

/// "67 MB", "2.0 GB"
pub fn size(bytes: u64) -> String {
    match bytes {
        1_000_000_000.. => format!("{:.1} GB", bytes as f64 / 1e9),
        _ => format!("{} MB", bytes.div_ceil(1_000_000)),
    }
}

/// A file an engine needs.
struct Need {
    pin: Pinned,
    url: String,
    path: PathBuf,
}

/// https://huggingface.co/gradium/phonon-31m-en (Apache-2.0) and its voices (Apache-2.0).
const PHONON: &str =
    "https://huggingface.co/gradium/phonon-31m-en/resolve/92741c5b07d085ff840e26fea8ce43110b87852f";
const PHONON_VOICES: &str = "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices";
const PHONON_FILES: [Pinned; 13] = [
    pin(
        "model.q8.gguf",
        64_512_352,
        "a7d9aad2cd6dc66473f24a08bc6d2939030ef4d751ef82349361fbef3272dbae",
    ),
    pin(
        "tokenizer.json",
        277_967,
        "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936",
    ),
    pin(
        "config.json",
        4_634,
        "b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85",
    ),
    voice(
        "4SZHfMpw-p46Ywgs.safetensors",
        "6b3da6e2d796a20c51af892c482bd6509fb88267a221aff83c870843dee2a123",
    ),
    voice(
        "NbpkqMVS3CJeq2j8.safetensors",
        "97c7f8c253413574406ab80dd23f49c3ebb2517163b00a9bf86b9c4cf43e7e23",
    ),
    voice(
        "nGzMHMPAWGaJFHOo.safetensors",
        "a0c3dcb91b2247eca56536be9ae8e8becc1c807b1136c5fe101552d6a155b24a",
    ),
    voice(
        "vjFyp2BcCyTlUmYb.safetensors",
        "958ea94da14f46dd48c7f64adac11ed2ad2aa45f7ccd165dfebab5272664402e",
    ),
    voice(
        "LMDIYE0Oa377Qh6Z.safetensors",
        "45c582673cb20edb04ddcca2b5a8865ddfb0a82599efadb269021e87d20fbdd4",
    ),
    voice(
        "d9XCyhjo4JhkHF1d.safetensors",
        "eab20e4f159b48cfbc01b1885804e24f681f80e7a64f909182763a4e3361bee8",
    ),
    voice(
        "6MFfc37kq0sBjBjy.safetensors",
        "0447c106505097813fd0101518973934e288341b187adbfb2d0bf9b4c9a0c02e",
    ),
    voice(
        "6PWnV0Nq4wu7RVBT.safetensors",
        "56494ee67d533ad227ff0dfd0b1c13ff5aa91f1ad6e596e66c2986ba3005e844",
    ),
    voice(
        "YyKcxPG7iIgS3jsK.safetensors",
        "3169d74b47a54d1eb15e4c243f56393abe9fe90c7e1c308ecf96ee67618b152a",
    ),
    voice(
        "lX3LavMNdlIbgEHH.safetensors",
        "d3f9429205e5906dcd3c78edaf7c9d5148c7e389e34c82c86f72f154adb5d923",
    ),
];

/// llama.cpp's copy of https://huggingface.co/Zyphra/ZONOS3-Mini (Apache-2.0).
const ZONOS: &str = "https://huggingface.co/ggml-org/ZONOS3-Mini-GGUF/resolve/932e429e3c75b5eda8325bf9c21f6c3d2b3059e2";
const ZONOS_MODEL: Pinned = pin(
    "ZONOS3-Mini-Q8_0.gguf",
    854_726_208,
    "60568efc88e2f9231f4f5c061e246421f575986642d72ab9ae68f77d6cf76be4",
);
const ZONOS_PROJECTOR: Pinned = pin(
    "mmproj-ZONOS3-Mini-F32.gguf",
    1_142_502_880,
    "aeeb92325b4b6927bef656390b78e1246148065f947d8b59c2663557a809414d",
);

/// A made-up Filipina speaker by O. P. Asis, free to use when the app names the work; `CREDITS.md`
/// does. https://doi.org/10.5281/zenodo.24022272
const SAMPLE_URL: &str = "https://huggingface.co/CholoAsis/qnvoice-filipino-voxcpm2-gguf/resolve/87f3d9dffcea97c195755a171da6802bc841ecfc/voice-reference.wav";
const SAMPLE: Pinned = pin(
    "tala.wav",
    143_410,
    "082bd750066073c76f248efa63548e1c8662c086360eccc15cdcf8ae27209d50",
);

const fn pin(file: &'static str, bytes: u64, sha256: &'static str) -> Pinned {
    Pinned {
        label: "voice model",
        file,
        bytes,
        sha256,
    }
}

const fn voice(file: &'static str, sha256: &'static str) -> Pinned {
    pin(file, 256_136, sha256)
}

/// The llama.cpp release that runs ZONOS3-Mini (MIT). A new one needs every size and digest below.
const LLAMA: &str = "b13368";

/// llama.cpp's own build for this computer. There is none for a Mac with an Intel chip.
fn program() -> Option<Pinned> {
    let (file, bytes, sha256) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => (
            "llama-b13368-bin-macos-arm64.tar.gz",
            17_629_551,
            "615d610946ca893197d29d6fe4fced29db4a65aafc06c6883617902cdf8b066c",
        ),
        ("windows", "x86_64") => (
            "llama-b13368-bin-win-vulkan-x64.zip",
            30_696_248,
            "77549767d85ad0fa04d8c5823394baad7b24ee032e2f444b065c65d51e125a07",
        ),
        ("windows", "aarch64") => (
            "llama-b13368-bin-win-cpu-arm64.zip",
            15_285_060,
            "657c75770f99e64ad1be8714244af0889e68fa77cb12fc080867e497286c7598",
        ),
        ("linux", "x86_64") => (
            "llama-b13368-bin-ubuntu-x64.tar.gz",
            24_501_903,
            "20bc773e5520fd593df1cd7f51d9845f4b7e565296fbda940db739727358ba83",
        ),
        ("linux", "aarch64") => (
            "llama-b13368-bin-ubuntu-arm64.tar.gz",
            19_904_357,
            "d8d87879ea308f4f3e6bfcd2ed2b913e39da20d1da890958607be6aa51494580",
        ),
        _ => return None,
    };
    Some(Pinned {
        label: "program that runs the voice model",
        file,
        bytes,
        sha256,
    })
}

fn phonon_dir() -> PathBuf {
    config::home().join("models/phonon-31m")
}

fn zonos_dir() -> PathBuf {
    config::home().join("models/zonos3-mini")
}

/// Where the unpacked llama.cpp is.
fn program_dir() -> PathBuf {
    config::home().join(format!("programs/llama-{LLAMA}"))
}

fn server() -> PathBuf {
    program_dir().join(format!("llama-server{}", std::env::consts::EXE_SUFFIX))
}

/// The model files of an engine that runs on this computer.
fn needs(engine: Engine) -> Vec<Need> {
    let hosted = |base: &str, dir: PathBuf, pin: Pinned| Need {
        url: format!("{base}/{}", pin.file),
        path: dir.join(pin.file),
        pin,
    };
    match engine {
        Engine::Phonon => PHONON_FILES
            .into_iter()
            .map(|pin| {
                let base = if pin.file.ends_with(".safetensors") {
                    PHONON_VOICES
                } else {
                    PHONON
                };
                hosted(base, phonon_dir(), pin)
            })
            .collect(),
        Engine::Zonos => vec![
            hosted(ZONOS, zonos_dir(), ZONOS_MODEL),
            hosted(ZONOS, zonos_dir(), ZONOS_PROJECTOR),
            Need {
                url: SAMPLE_URL.into(),
                path: zonos_dir().join(SAMPLE.file),
                pin: SAMPLE,
            },
        ],
        Engine::Gemini | Engine::ElevenLabs | Engine::Higgsfield => Vec::new(),
    }
}

/// How much an engine still has to download.
fn missing(engine: Engine) -> u64 {
    let files: u64 = needs(engine)
        .iter()
        .filter(|need| !need.pin.is_at(&need.path))
        .map(|need| need.pin.bytes)
        .sum();
    match program() {
        Some(archive) if engine == Engine::Zonos && !server().is_file() => files + archive.bytes,
        _ => files,
    }
}

pub(super) fn needs_download(voice: &Voice) -> Option<NeedsDownload> {
    let bytes = missing(voice.engine);
    (bytes > 0).then(|| NeedsDownload {
        voice: voice.name.clone(),
        bytes,
    })
}

/// Makes sure the voice's files are here and are the pinned ones. Whatever is missing is only
/// downloaded when the person agreed to it.
pub(super) fn install(
    voice: &Voice,
    agreed: bool,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<()> {
    let first = needs_download(voice);
    let bytes = first.as_ref().map_or(0, |first| first.bytes);
    if let Some(first) = first.filter(|_| !agreed) {
        return Err(first.into());
    }
    // The person agreed to one download, so its files count to 100% once, together.
    let (mut before, mut told) = (0, 0);
    if bytes > 0 {
        progress("Voice download 0%");
    }
    let mut fetch = |pin: &Pinned, url: &str, path: &Path| {
        let mut tell = |line: &str| {
            let part = line.strip_prefix("Model download ");
            let part = part.and_then(|part| part.strip_suffix('%')?.parse::<u64>().ok());
            if let Some(part) = part {
                let done = (before + pin.bytes * part / 100) * 100 / bytes.max(1);
                if done > told {
                    told = done;
                    progress(&format!("Voice download {done}%"));
                }
            } else if !line.starts_with("Downloading the ") {
                progress(line);
            }
        };
        let missing = !pin.is_at(path);
        ensure_file(pin, url, path, &mut tell, cancel)?;
        if missing {
            before += pin.bytes;
        }
        anyhow::Ok(())
    };
    for need in needs(voice.engine) {
        fetch(&need.pin, &need.url, &need.path)?;
    }
    if voice.engine == Engine::Zonos && !server().is_file() {
        let archive = program().context("this computer cannot run the voice model")?;
        let url = format!(
            "https://github.com/ggml-org/llama.cpp/releases/download/{LLAMA}/{}",
            archive.file
        );
        let path = program_dir().with_file_name(archive.file);
        fetch(&archive, &url, &path)?;
        unpack(&path, &program_dir())?;
        crate::download::discard(&path);
    }
    Ok(())
}

/// Unpacks a release of llama.cpp, checked against its digest before, into `dir`, which appears
/// only once it is complete.
fn unpack(archive: &Path, dir: &Path) -> Result<()> {
    let parent = dir.parent().context("the program needs a folder")?;
    let fresh = tempfile::tempdir_in(parent)?;
    let file = std::fs::File::open(archive)?;
    if archive.extension().is_some_and(|e| e == "zip") {
        zip::ZipArchive::new(file)?.extract(fresh.path())?;
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(fresh.path())?;
    }
    // The Mac and Linux archives hold one folder, the Windows ones the files themselves.
    let inside = fresh.path().join(format!("llama-{LLAMA}"));
    let from = if inside.is_dir() {
        inside.as_path()
    } else {
        fresh.path()
    };
    // What a broken or half deleted copy left.
    let _ = std::fs::remove_dir_all(dir);
    std::fs::rename(from, dir).with_context(|| format!("saving {}", dir.display()))
}

pub(super) fn zonos_files() -> zonos::Files {
    zonos::Files {
        program: server(),
        model: zonos_dir().join(ZONOS_MODEL.file),
        projector: zonos_dir().join(ZONOS_PROJECTOR.file),
    }
}

/// The folder of the English model and the file of one of its voices.
pub(super) fn phonon_files(voice: &str) -> (PathBuf, PathBuf) {
    let dir = phonon_dir();
    let voice = dir.join(format!("{voice}.safetensors"));
    (dir, voice)
}

/// What a cached line was made with, so that a new model says it again.
pub(super) fn version(chosen: &Chosen) -> Result<String> {
    let sample = match &chosen.sample {
        Some(path) => crate::download::sha256_hex(std::fs::File::open(path)?)?,
        None => String::new(),
    };
    let model = match chosen.voice.engine {
        Engine::Phonon => PHONON_FILES[0].sha256,
        Engine::Zonos => ZONOS_MODEL.sha256,
        Engine::Gemini => "gemini-3.8-flash-tts",
        Engine::ElevenLabs => "eleven_v4",
        Engine::Higgsfield => return Ok(higgsfield::version(chosen.theirs.as_ref())),
    };
    Ok(format!("{model} {sample}"))
}
