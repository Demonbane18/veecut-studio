//! Songs, sounds and voices that people ask for and only Higgsfield makes, for credits. Typed words
//! get one ready and never pay for it: a window opens the form that says the price, with the words
//! in it, and a terminal names the command.

use super::understand::{Known, Lexeme, as_typed, known, lex, understand};
use super::{Match, Scene};
use crate::speak::{self, Engine};

/// What Higgsfield could make of a request. The words may be empty, for the person to write.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Paid {
    /// "a happy song about my cat"
    Song(String),
    /// "dog barking twice"
    Sound(String),
    Voice {
        /// What to read.
        text: String,
        /// The id of the voice, when one was named.
        voice: Option<String>,
    },
}

const MAKE: &[&str] = &[
    "make", "create", "generate", "write", "compose", "produce", "gawa", "gawan", "gumawa",
    "igawa", "magawa",
];
const SONG: &[&str] = &["song", "songs", "kanta", "kantang", "awit", "jingle"];
/// VeeCut makes music without words by itself, so these need to be about something.
const MUSIC: &[&str] = &["music", "musika", "tugtog", "track"];
const SOUND: &[&str] = &["sound", "sounds", "sfx", "tunog"];
const EFFECT: &[&str] = &["effect", "effects", "fx"];
/// What stands before a thing that is not there yet.
const ONE: &[&str] = &["a", "an", "some", "one", "ng", "isang"];
const VOICE: &[&str] = &[
    "voice",
    "voices",
    "boses",
    "narrator",
    "voiceover",
    "voice-over",
];
const ABOUT: &[&str] = &["about", "tungkol"];
/// "Make the song louder" is about one that is there.
const THERE: &[&str] = &[
    "the", "my", "this", "that", "these", "those", "yung", "ung", "ang", "itong", "yang",
];
/// Words between the verb and what is made: "gawa ka nga ng", "make me a".
const SMALL: &[&str] = &[
    "a", "an", "me", "us", "some", "one", "please", "pls", "ka", "mo", "ako", "nga", "po", "ng",
    "na", "naman", "lang", "isang", "ko", "namin", "natin",
];

/// What `text` asks Higgsfield for. `None` when VeeCut does it by itself, for free, or when it asks
/// for something else.
pub fn paid(text: &str, scene: &Scene) -> Option<Paid> {
    let steps = understand(text, scene);
    if !steps.is_empty() {
        return voice_step(&steps);
    }
    let mut words = lex(text);
    let named = words
        .iter()
        .position(|w| !w.quoted && w.word.starts_with("higgsfield"));
    if let Some(at) = named {
        // "with Higgsfield", "gamit ang Higgsfield"
        const WITH: &[&str] = &[
            "with", "using", "via", "from", "in", "gamit", "ang", "sa", "ng",
        ];
        words.remove(at);
        let before = words[..at].iter().rev();
        let with = before.take_while(|w| WITH.contains(&w.word.as_str()));
        let from = at - with.count();
        words.drain(from..at);
    }
    let is = |w: &Lexeme, list: &[&str]| !w.quoted && list.contains(&w.word.as_str());
    let place = |list: &[&str]| words.iter().position(|w| is(w, list));
    if named.is_some() && place(VOICE).is_some() {
        let text = words.iter().find(|w| w.quoted).map(|w| w.raw.clone());
        return Some(Paid::Voice {
            text: text.unwrap_or_default(),
            voice: None,
        });
    }
    let verb = place(MAKE)?;
    let new = |thing: usize| thing > verb && !words[verb..thing].iter().any(|w| is(w, THERE));
    let about = place(ABOUT).is_some() || named.is_some();
    let song = place(SONG).or_else(|| place(MUSIC).filter(|_| about));
    let small = |w: &&Lexeme| is(w, SMALL);
    // From the first word that says something to the end, as it was typed.
    let rest = |from: usize| {
        let from = from + words[from..].iter().take_while(small).count();
        match from < words.len() {
            // "Can you make a song about my cat?" asks VeeCut, not the cat.
            true => as_typed(&words, from..words.len())
                .trim_end_matches('?')
                .to_owned(),
            false => String::new(),
        }
    };
    if let Some(song) = song.filter(|song| new(*song)) {
        // "Make a song" alone leaves what it is about to the person.
        let says = words.len() > song + 1 || !words[verb + 1..song].iter().all(|w| small(&w));
        return Some(Paid::Song(if says {
            rest(verb + 1)
        } else {
            String::new()
        }));
    }
    let sound = place(SOUND).filter(|sound| new(*sound))?;
    // "Make it sound like a robot" is about how something sounds.
    let named = words[verb..sound].iter().any(|w| is(w, ONE));
    let effect = words.get(sound + 1).is_some_and(|w| is(w, EFFECT));
    if !named && !effect {
        return None;
    }
    // "sound effect of a dog barking", "tunog ng tahol ng aso": what comes after that is the sound.
    let after = words[sound..]
        .iter()
        .take_while(|w| is(w, SOUND) || is(w, EFFECT) || is(w, &["of", "like"]))
        .count();
    let after = sound + after;
    // "Make a whoosh sound" is one that VeeCut has, for free.
    let from = verb + 1 + words[verb + 1..].iter().take_while(small).count();
    if let (Known::Meaning("SOUND"), used) = known(&words[from..])
        && from + used == words.len()
        && used > 1
    {
        return None;
    }
    Some(Paid::Sound(match rest(after) {
        words if !words.is_empty() => words,
        // "make a creaky door sound"
        _ => rest(verb + 1),
    }))
}

/// A voice-over by a voice that costs credits, which a request can name.
fn voice_step(steps: &[Match]) -> Option<Paid> {
    let read = steps.iter().find(|step| step.action == "voice_over")?;
    let name = read.inputs.get("voice")?;
    let voice = speak::find_voice(name)?;
    (voice.engine == Engine::Higgsfield).then(|| Paid::Voice {
        text: read.inputs.get("text").cloned().unwrap_or_default(),
        voice: Some(voice.id),
    })
}
