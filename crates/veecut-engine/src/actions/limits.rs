//! How far a request goes: "add music, not too loud", "cut the pauses but keep it natural", "speed up
//! the silent parts, not the talking". Such words ask for nothing by themselves. They hold back the
//! step before them, or name something it leaves alone anyway.

use std::collections::BTreeSet;

use super::understand::{Known, Lexeme, Reader, known};
use super::words::FILLING;
use super::{InputKind, Inputs, Match, find};

type Words = &'static [&'static str];

/// What a limit can begin with, in the middle of a sentence too.
pub(super) const NOT: Words = &[
    "not", "no", "don't", "dont", "never", "without", "nothing", "except", "wag", "huwag", "hindi",
    "di", "maliban",
];
const TOO: Words = &[
    "too",
    "so",
    "that",
    "super",
    "very",
    "overly",
    "masyado",
    "masyadong",
    "sobra",
    "sobrang",
    "gaano",
    "gaanong",
    "ganun",
    "ganung",
];
const KEEP: Words = &[
    "keep",
    "leave",
    "stay",
    "basta",
    "hayaan",
    "iwan",
    "galawin",
    "isama",
    "touch",
    "touching",
    "changing",
    "include",
    "preserve",
    "panatilihin",
];
/// How something usually is.
const USUAL: Words = &[
    "natural",
    "normal",
    "same",
    "usual",
    "original",
    "realistic",
    "regular",
    "pitch",
    "dati",
    "visible",
    "readable",
];
/// What nobody wants changed: "keep the rest", "change nothing else", "wag galawin yung iba".
const REST: Words = &[
    "else",
    "rest",
    "other",
    "others",
    "remaining",
    "existing",
    "unchanged",
    "untouched",
    "intact",
    "alone",
    "timing",
    "iba",
    "ibang",
    "same",
    "changing",
];
/// What else such a sentence is made of.
const SPARING: Words = &[
    "change",
    "changed",
    "nothing",
    "anything",
    "everything",
    "content",
    "contents",
    "exactly",
    "still",
    "way",
    "was",
    "were",
    "line",
    "lines",
    "clip",
    "clips",
    "text",
    "texts",
    "title",
    "titles",
    "caption",
    "captions",
    "word",
    "words",
    "sound",
    "sounds",
    "music",
    "time",
    "times",
    "after",
    "before",
    "stays",
    "remains",
    "remain",
    "baguhin",
    "mo",
    "nang",
    "lahat",
    "ganun",
];
/// "Not too …" with one of these only means not too much.
const MUCH: Words = &[
    "crazy",
    "flashy",
    "obvious",
    "choppy",
    "distracting",
    "cheesy",
    "weird",
    "jarring",
    "harsh",
    "noticeable",
    "aggressive",
    "fancy",
    "wild",
    "hard",
    "oa",
    "halata",
    "many",
    "often",
    "marami",
    "maraming",
    "madami",
    "madalas",
];

/// What each action does more of, so that "not too …" asks it for less, and what it leaves as it is,
/// so that "but not …" asks for nothing. An action that is not here takes no limit.
const REACH: &[(&str, Words, Words)] = &[
    (
        "cut_pauses",
        &["FAST", "TIGHT", "SHORT", "PAUSE"],
        &["VOICE", "TALKING", "CAPTION", "MUSIC", "SOUND", "TITLE"],
    ),
    (
        "cut_retakes",
        &["SHORT"],
        &["VOICE", "CAPTION", "MUSIC", "TITLE", "PAUSE"],
    ),
    (
        "make_shorter",
        &["SHORT", "FAST"],
        &["CAPTION", "MUSIC", "TITLE"],
    ),
    (
        "add_captions",
        &["BIG", "SMALL", "BRIGHT"],
        &["FACE", "MUSIC", "TITLE", "VOICE"],
    ),
    (
        "caption_style",
        &["BIG", "BRIGHT", "VIVID"],
        &["FACE", "TITLE"],
    ),
    ("caption_size", &["BIG", "SMALL"], &["FACE", "TITLE"]),
    (
        "remove_captions",
        &[],
        &[
            "TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD", "MUSIC", "VOICE", "SOUND", "AUDIO",
        ],
    ),
    ("add_hook", &["BIG", "SMALL"], &["FACE", "CAPTION"]),
    ("add_title", &["BIG", "SMALL"], &["FACE", "CAPTION"]),
    (
        "change_text",
        &["BIG", "SMALL"],
        &["FACE", "CAPTION", "ONBEAT", "BEAT"],
    ),
    ("move", &[], &["CAPTION", "VOICE", "TITLE", "FACE", "MUSIC"]),
    ("name_tag", &["BIG", "SMALL"], &["FACE", "CAPTION"]),
    ("end_card", &["BIG", "SMALL"], &["FACE", "CAPTION"]),
    ("add_sticker", &["BIG", "SMALL"], &["FACE", "CAPTION"]),
    (
        "add_music",
        &["LOUDER"],
        &["VOICE", "TALKING", "AUDIO", "SOUND"],
    ),
    ("remove_music", &[], &["VOICE", "AUDIO", "SOUND", "CAPTION"]),
    ("add_sounds", &["LOUDER"], &["VOICE", "MUSIC", "AUDIO"]),
    ("clean_voice", &["CLEAN"], &["VOICE", "MUSIC", "AUDIO"]),
    ("volume", &["LOUDER", "QUIETER", "FAINT", "CALM"], &[]),
    ("mute", &[], &[]),
    (
        "picture_here",
        &["BIG", "SMALL"],
        &["FACE", "CAPTION", "VOICE"],
    ),
    ("add_broll", &[], &["FACE", "CAPTION", "VOICE", "AUDIO"]),
    ("blur_background", &["HIDE"], &["FACE"]),
    ("remove_background", &[], &["FACE"]),
    (
        "cinematic",
        &["DARK", "BRIGHT", "WARM", "COOL", "CINEMATIC"],
        &["CAPTION", "TITLE", "TEXT"],
    ),
    (
        "filter",
        &["DARK", "BRIGHT", "WARM", "COOL", "VIVID", "DULL", "VINTAGE"],
        &[
            "CAPTION", "TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD", "STICKER",
        ],
    ),
    (
        "colors",
        &[
            "DARK", "BRIGHT", "WARM", "COOL", "VIVID", "DULL", "SHARP", "CONTRAST",
        ],
        &[
            "CAPTION", "TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD", "STICKER",
        ],
    ),
    ("smooth_skin", &["SMOOTH", "CLEAN"], &[]),
    (
        "effect",
        &[
            "SHAKE", "GLITCH", "GLOW", "GRAIN", "FLICKER", "BRIGHT", "DARK",
        ],
        &["CAPTION", "TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD"],
    ),
    (
        "punch_ins",
        &["ZOOM", "CLOSER", "FAST"],
        &["CAPTION", "TITLE"],
    ),
    ("slow_motion", &["SLOW"], &["MUSIC", "CAPTION"]),
    ("speed_up", &["FAST"], &["MUSIC", "CAPTION", "HIGHVOICE"]),
    (
        "speed_silence",
        &["FAST"],
        &["VOICE", "TALKING", "MUSIC", "CAPTION"],
    ),
    (
        "transition",
        &["FAST", "SLOW", "FLASH"],
        &["CAPTION", "VOICE", "MUSIC"],
    ),
    ("speed_ramp", &["FAST", "SLOW"], &["MUSIC"]),
    ("steady", &["SMOOTH"], &["FACE"]),
    ("change_shape", &[], &["FACE", "CAPTION"]),
];

/// What is said, beside the words that mean it elsewhere too: "not the talking".
const TALK: Words = &["talking", "speaking", "salita", "nagsasalita"];

/// Less of anything: "keep it subtle", "just a little".
const GENTLE: Words = &[
    "BIT", "LIGHT", "GENTLE", "SMALL", "LESS", "MINIMAL", "CLEAN", "SMOOTH", "CALM", "QUIETER",
    "FAINT", "SOFTLY", "USUAL",
];

/// What some words say about how far a request goes.
pub(super) struct Limit {
    not: bool,
    keep: bool,
    /// The qualities and things it names, by meaning.
    of: BTreeSet<&'static str>,
}

impl Limit {
    /// "Quieter under my voice"
    pub fn ducks(&self) -> bool {
        const HOW: Words = &[
            "DUCK", "QUIETER", "FAINT", "SOFTLY", "LIGHT", "GENTLE", "CALM", "VOICE", "TALKING",
        ];
        self.of.contains("DUCK") && self.of.iter().all(|m| HOW.contains(m))
    }
}

/// None when `words` say more than how far something goes.
pub(super) fn limit(words: &[Lexeme]) -> Option<Limit> {
    // "Too loud" is loud here, whatever it asks for elsewhere.
    let is_too = |word: &&Lexeme| TOO.contains(&word.word.as_str());
    let too = words.iter().any(|word| is_too(&word));
    let words: Vec<Lexeme> = words.iter().filter(|w| !is_too(w)).cloned().collect();
    let mut limit = Limit {
        not: false,
        keep: false,
        of: BTreeSet::new(),
    };
    let mut i = 0;
    while i < words.len() {
        if words[i].quoted {
            return None;
        }
        let word = words[i].word.as_str();
        if NOT.contains(&word) {
            // Two of them are more than anybody can count on.
            if std::mem::replace(&mut limit.not, true) {
                return None;
            }
            i += 1;
            continue;
        }
        let (found, used) = known(&words[i..]);
        match found {
            _ if KEEP.contains(&word) => limit.keep = true,
            _ if USUAL.contains(&word) => {
                limit.of.insert("USUAL");
            }
            _ if MUCH.contains(&word) => {
                limit.of.insert("STRONG");
            }
            // One word each, whatever longer forms begin with it.
            Known::Nothing if TALK.contains(&word) => {
                limit.of.insert("TALKING");
            }
            _ if used == 1 && word == "quiet" => {
                limit.of.insert("QUIETER");
            }
            Known::Meaning("TRIM") if word == "clear" => {
                limit.of.insert("CLEARER");
            }
            Known::Meaning("LOWER") => {
                limit.of.insert("QUIETER");
            }
            Known::Small
            | Known::Meaning("ASIDE" | "MAKE" | "ALL" | "SPEED" | "ONLY" | "MORE" | "VOLUME") => {
                i += used;
                continue;
            }
            Known::Meaning(meaning) => {
                limit.of.insert(meaning);
                i += used;
                continue;
            }
            Known::Nothing => return None,
        }
        i += 1;
    }
    if limit.of.is_empty() {
        // "Wag masyado"
        if !(limit.not && too) {
            return None;
        }
        limit.of.insert("STRONG");
    }
    Some(limit)
}

/// Whether `words` only protect the rest of the edit, which stays as it is anyway: "keep existing
/// content unchanged", "change nothing else", "with at most two seconds extra". `before` is what was
/// said so far.
pub(super) fn spares(words: &[Lexeme], before: &[Lexeme]) -> bool {
    if words.iter().any(|w| w.quoted) {
        return false;
    }
    let text: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
    let has = |list: Words| text.iter().any(|w| list.contains(w));
    let only = |lists: &[Words]| {
        let small = |w: &str| FILLING.contains(&w) || w == ",";
        text.iter()
            .all(|w| small(w) || lists.iter().any(|list| list.contains(w)))
    };
    let said = |list: Words| before.iter().any(|w| list.contains(&w.word.as_str()));
    let quoted = before.iter().any(|w| w.quoted);
    let rest = has(REST) && (has(KEEP) || has(NOT) || has(&["change", "stays", "remains"]));
    // "Keep everything after it"
    let whole = has(KEEP) && has(&["everything", "lahat"]);
    if (rest || whole) && only(&[REST, SPARING, KEEP, NOT]) {
        return true;
    }
    // "Keep only the first 30 seconds and delete the rest"
    const CUTS: Words = &["cut", "delete", "remove", "tanggalin", "alisin", "burahin"];
    const KEPT: Words = &["keep", "only", "itira"];
    if said(KEPT) && has(CUTS) && has(REST) && only(&[CUTS, REST, SPARING]) {
        return true;
    }
    // "Cut “…”. Remove only that sentence, with at most two seconds extra."
    const ONE: Words = &["that", "it", "yun", "yan"];
    const NAMED: Words = &["sentence", "line", "phrase", "part", "word", "words", "bit"];
    let again = quoted || said(CUTS) && has(CUTS);
    if again && has(&["only", "just", "lang"]) && has(ONE) {
        return only(&[CUTS, &["only", "just"], ONE, NAMED]);
    }
    let extra = quoted && has(&["extra", "more"]) && has(&["most", "than"]);
    if extra
        && only(&[
            &[
                "at", "most", "no", "more", "than", "extra", "seconds", "second",
            ],
            NUMBERS_AS_WORDS,
        ])
    {
        return true;
    }
    // Music goes on to the end by itself.
    let song = |w: &Lexeme| {
        [".mp3", ".wav", ".m4a"]
            .iter()
            .any(|end| w.word.ends_with(end))
            || matches!(known(std::slice::from_ref(w)).0, Known::Meaning("MUSIC"))
    };
    const LOOPS: Words = &["loop", "looping", "looped", "repeat", "repeating"];
    before.iter().any(song)
        && has(LOOPS)
        && only(&[
            LOOPS,
            &["if", "when", "needed", "necessary", "kung", "kailangan"],
        ])
}

/// Numbers as people write them out, up to what "at most … extra" can mean.
const NUMBERS_AS_WORDS: Words = &["a", "one", "two", "three", "half", "1", "2", "3", "0.5"];

impl Reader<'_> {
    /// `steps` with the last one that `limit` can be about held back. None when there is none.
    pub(super) fn held(&self, steps: &[Match], limit: &Limit) -> Option<Vec<Match>> {
        let find = |(i, step)| Some((i, self.hold(step, limit)?));
        let (i, held) = steps.iter().enumerate().rev().find_map(find)?;
        Some([&steps[..i], &held, &steps[i + 1..]].concat())
    }

    fn hold(&self, step: &Match, limit: &Limit) -> Option<Vec<Match>> {
        let (_, more, leaves) = REACH.iter().find(|(id, ..)| *id == step.action)?;
        let of = step.inputs.get("of").map(String::as_str);
        // Lowering the music leaves the voice alone.
        let others = [("music", "MUSIC"), ("voice", "VOICE"), ("sounds", "SOUND")];
        let left = |meaning: &str| {
            let other = others.iter().find(|(_, other)| *other == meaning);
            leaves.contains(&meaning)
                || ["volume", "mute"].contains(&step.action)
                    && other.is_some_and(|(id, _)| of.is_some_and(|of| of != *id))
                    && of != Some("everything")
        };
        // "Keep my voice clear" is about the voice too.
        let how = ["USUAL", "CLEARER", "LOUDER"];
        if (limit.not || limit.keep)
            && limit.of.iter().any(|m| left(m))
            && limit.of.iter().all(|m| left(m) || how.contains(m))
        {
            return Some(vec![step.clone()]);
        }
        let within = |list: &[&str]| limit.of.iter().all(|m| list.contains(m));
        // Music does that by itself.
        if step.action == "add_music"
            && (limit.ducks() || limit.not && limit.of.len() == 1 && limit.of.contains("DROWN"))
        {
            return Some(vec![step.clone()]);
        }
        let less = match limit.not {
            true => within(&[*more, &["STRONG", "TOOMANY"]].concat()),
            false => within(GENTLE),
        };
        if !less {
            return None;
        }
        let mut inputs = step.inputs.clone();
        // Half as far from the usual speed.
        let nearer = |usual: f64| {
            let given = step
                .inputs
                .get("speed")
                .and_then(|speed| speed.parse().ok());
            let speed: f64 = 1.0 + (given.unwrap_or(usual) - 1.0) / 2.0;
            ((speed * 100.0).round() / 100.0).to_string()
        };
        let (id, value) = match step.action {
            // "Something calm" says which music, not how loud.
            "add_music" if !limit.not && within(&["CALM"]) => {
                if inputs.contains_key("file") || inputs.contains_key("bed") {
                    return Some(vec![step.clone()]);
                }
                ("bed", "pads".to_string())
            }
            "add_music" => return Some(vec![step.clone(), self.quieter_music()]),
            "cut_pauses" if inputs.get("pace").is_some_and(|pace| pace == "calm") => {
                return Some(vec![step.clone()]);
            }
            "cut_pauses" => ("pace", "natural".into()),
            "speed_up" => ("speed", nearer(2.0)),
            "slow_motion" => ("speed", nearer(0.5)),
            "speed_silence" => ("speed", nearer(8.0)),
            _ => {
                let strength = find(step.action)?
                    .inputs
                    .iter()
                    .find(|i| i.id == "strength");
                let soft = strength.and_then(|input| match input.kind {
                    InputKind::Choice { options, .. } => options.first().map(|(id, _)| *id),
                    _ => None,
                });
                // Without a strength it does no more than that already. "Smaller" is a wish of its
                // own.
                let Some(soft) = soft else {
                    let wish = ["SMALL", "LESS", "QUIETER", "FAINT"];
                    let wish = !limit.not && limit.of.iter().any(|m| wish.contains(m));
                    return (!wish).then(|| vec![step.clone()]);
                };
                ("strength", soft.into())
            }
        };
        inputs.insert(id.into(), value);
        Some(vec![self.matched(step.action, inputs)])
    }

    /// The step after adding music that should not be loud.
    pub(super) fn quieter_music(&self) -> Match {
        let inputs = [("change", "quieter"), ("of", "music")];
        let inputs: Inputs = inputs.map(|(id, value)| (id.into(), value.into())).into();
        self.matched("volume", inputs)
    }
}
