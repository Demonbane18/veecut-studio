//! What typed words mean, in English and Taglish, without a model. Strict on purpose: every word
//! of a request must be accounted for, or the whole request goes back to the caller for an agent.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use anyhow::{Result, bail};

use super::said::Said;
use super::words::*;
use super::{
    Action, InputKind, Inputs, Match, Scene, all, asks, clock, find, limits, parts, picture, quote,
    seconds,
};
use crate::captions;
use crate::project::{AssetKind, Canvas, Color, FilterLook, Item, ItemBody, SCENERY};
use crate::stickers;

/// "#FFE100", or a colour by its name here: "yellow", "dilaw".
pub(super) fn parse_color(text: &str) -> Result<Color> {
    let name = text.trim().to_lowercase();
    match COLORS.iter().find(|(known, _)| *known == name) {
        Some((_, color)) => Ok(*color),
        None => Color::parse(text).map_err(|_| {
            anyhow::anyhow!(
                "{text:?} is not a color. Write it as #RRGGBB or as a name such as yellow."
            )
        }),
    }
}

pub(super) fn color_name(color: Color) -> String {
    COLORS
        .iter()
        .find(|(_, known)| *known == color)
        .map_or_else(|| color.to_string(), |(name, _)| (*name).to_string())
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Slot {
    /// A quoted text nobody said what for.
    Quote(String),
    /// Something said in the video.
    Spoken(String),
    /// Text to put on screen.
    Written(String),
    At(f64),
    /// "for 3 seconds"
    For(f64),
    /// "30 seconds"; true after "to", "in" or "under".
    Length(f64, bool),
    /// "10 seconds shorter"
    By(f64),
    Range(f64, f64),
    /// "after 0:20"
    Past(f64),
    /// "before 0:20"
    Until(f64),
    /// "the second clip"; 0 is the last one.
    Nth(usize),
    /// "the second line", "the last sentence"; 0 is the last one.
    Line(usize),
    /// "2x", "at 80%"
    Times(f64),
    /// "by 20%", "20% slower": by how much it changes.
    Part(f64),
    Shape(&'static str),
    Color(Color),
    Area(&'static str),
    /// "the left half"
    Half(&'static str),
    /// Who reads a voice-over, by name.
    Voice(String),
    /// The name of a file in the project or the workspace.
    File(String, AssetKind),
    Style(String),
    /// The name of a sticker.
    Sticker(&'static str),
    Here,
    /// True for "this clip", false for "this" alone.
    This(bool),
    /// "some parts": not all of the video, whatever else is said about it.
    Piece,
}

/// One word of a request: as typed, and lowercase without punctuation around it.
#[derive(Clone, Debug)]
pub(super) struct Lexeme {
    pub raw: String,
    pub word: String,
    pub quoted: bool,
    /// What was typed right behind it when that says something: `-` as in "i-cut", or `?`.
    pub tail: Option<char>,
    /// The signs that end it, as typed, when the words go on behind them: `,`, `?!`.
    pub signs: String,
    /// Everything between it and the next word, as typed.
    pub after: String,
}

struct Dictionary {
    /// Lowercase forms, one or more words, to their meaning.
    forms: HashMap<Vec<String>, &'static str>,
    longest: usize,
    /// Every word the reader knows, by stem: what a typo may stand for.
    words: HashMap<String, &'static str>,
}

static DICTIONARY: LazyLock<Dictionary> = LazyLock::new(|| {
    let mut forms = HashMap::new();
    let mut longest = 1;
    for (meaning, ways) in MEANINGS {
        for way in *ways {
            let words: Vec<&str> = way.split(' ').collect();
            let key = form(&words);
            longest = longest.max(key.len());
            forms.entry(key).or_insert(*meaning);
        }
    }
    let ways = MEANINGS.iter().flat_map(|(_, ways)| ways.iter().copied());
    let words = ways
        .chain(SHAPES.iter().chain(AREAS).map(|(name, _)| *name))
        .chain(COLORS.iter().map(|(name, _)| *name))
        .chain([SPOKEN, WRITTEN, FILLING, REFUSED, JOINS].concat())
        .chain([
            "seconds", "minutes", "first", "last", "speed", "under", "from", "until", "percent",
        ])
        .flat_map(|way| way.split(' '))
        .map(|word| (stem(word), word))
        .collect();
    Dictionary {
        forms,
        longest,
        words,
    }
});

type Pattern = (&'static Action, Vec<BTreeSet<String>>);

/// The meanings of every way to ask for each action.
pub(super) static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let ways = |action: &Action| action.words.iter().map(|way| meanings(&lex(way))).collect();
    all().iter().map(|action| (action, ways(action))).collect()
});

/// What a form is looked up by: its stems, without the particles inside it.
fn form(words: &[&str]) -> Vec<String> {
    let last = words.len() - 1;
    let inside = |i: &usize| *i == 0 || *i == last || !PARTICLES.contains(&words[*i]);
    (0..words.len())
        .filter(inside)
        .map(|i| stem(first_person(words[i])))
        .collect()
}

/// A word of "when she says" and "pag sinabi niya" as whoever speaks would say it.
fn as_speaker(word: &str) -> &str {
    match first_person(word) {
        "says" => "say",
        "mentions" => "mention",
        "niya" | "nya" | "nila" => "ko",
        "niyang" | "nyang" | "nilang" => "kong",
        word => word,
    }
}

/// People speak of who is on screen as I, she, he or they, and type "were" for "where".
fn first_person(word: &str) -> &str {
    match word {
        "he" | "she" | "they" | "we" => "i",
        "were" => "where",
        other => other,
    }
}

/// Lowercase, without a plural or a verb ending.
fn stem(word: &str) -> String {
    let word = word.trim_end_matches("'s");
    let long = word.chars().count();
    if !word.is_ascii() || long < 4 {
        return word.to_string();
    }
    let bare = if let Some(root) = word.strip_suffix("ing").filter(|r| r.len() >= 3) {
        root
    } else if let Some(root) = word.strip_suffix("ed").filter(|r| r.len() >= 3) {
        root
    } else if let Some(root) = word
        .strip_suffix('s')
        .filter(|r| !r.ends_with(['s', 'u', 'i']))
    {
        root
    } else {
        word
    };
    let bytes = bare.as_bytes();
    let n = bytes.len();
    let doubled = bare.len() < word.len()
        && n >= 4
        && bytes[n - 1] == bytes[n - 2]
        && !b"aeiouls".contains(&bytes[n - 1]);
    let bare = if doubled { &bare[..n - 1] } else { bare };
    bare.strip_suffix('e')
        .filter(|r| r.len() >= 3)
        .unwrap_or(bare)
        .to_string()
}

/// Edits between two words, a swap of neighbours counting as one.
pub(super) fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let same = a[i - 1] == b[j - 1];
            let mut cost = (last[j] + 1)
                .min(row[j - 1] + 1)
                .min(last[j - 1] + usize::from(!same));
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cost = cost.min(before[j - 2] + 1);
            }
            row.push(cost);
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

pub(super) fn lex(text: &str) -> Vec<Lexeme> {
    let text = text
        .replace(['“', '”', '„', '«', '»'], "\"")
        .replace(['’', '‘'], "'");
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let c = rest.chars().next().expect("not empty");
        if c.is_whitespace() {
            behind(&mut out, &rest[..c.len_utf8()]);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        // A quote opens at the start of a word and closes at the end of one.
        if matches!(c, '"' | '\'')
            && let Some(end) = rest[1..].char_indices().map(|(i, _)| i + 1).find(|&i| {
                rest[i..].starts_with(c)
                    && rest[i + 1..]
                        .chars()
                        .next()
                        .is_none_or(|next| !next.is_alphanumeric())
            })
            && end > 1
        {
            out.push(Lexeme {
                raw: rest[1..end].trim().to_string(),
                word: String::new(),
                quoted: true,
                tail: None,
                signs: String::new(),
                after: String::new(),
            });
            rest = &rest[end + 1..];
            continue;
        }
        let end = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace() || *c == '"')
            .map_or(rest.len(), |(i, _)| i)
            .max(c.len_utf8());
        push_word(&mut out, &rest[..end]);
        rest = &rest[end..];
    }
    // Nor does the one in "Paul D. Reyes".
    let capital = |w: &Lexeme| !w.quoted && w.raw.starts_with(char::is_uppercase);
    for i in (2..out.len().saturating_sub(1)).rev() {
        let (name, letter) = (&out[i - 2], &out[i - 1]);
        if out[i].word == ","
            && letter.signs == "."
            && letter.raw.chars().count() == 1
            && capital(letter)
            && capital(&out[i + 1])
            && !name.quoted
            && crate::hide::first_name(&name.raw)
        {
            let stop = out.remove(i);
            out[i - 1].after = format!(".{}", stop.after);
            out[i - 1].signs.clear();
        }
    }
    names_with_stops(&mut out);
    out
}

/// In a request that hides somebody, the stop of "J. Cruz", "MA. Teresa" and "DJ P. and Ana" ends
/// nothing.
fn names_with_stops(words: &mut Vec<Lexeme>) {
    const SHORT: [&str; 11] = [
        "ma", "sta", "sto", "st", "jr", "sr", "dr", "mr", "mrs", "ms", "engr",
    ];
    const HIDES: [&str; 7] = [
        "hide", "blur", "cover", "censor", "takpan", "itago", "palabuin",
    ];
    let hides = |w: &Lexeme| !w.quoted && HIDES.contains(&w.word.as_str());
    let Some(verb) = words.iter().take(4).position(hides) else {
        return;
    };
    let capital = |w: &Lexeme| !w.quoted && w.raw.starts_with(char::is_uppercase);
    for i in (verb + 2..words.len().saturating_sub(1)).rev() {
        let (before, next) = (&words[i - 1], &words[i + 1]);
        let short = before.raw.chars().count() == 1 || SHORT.contains(&before.word.as_str());
        if words[i].word != "," || before.signs != "." || !capital(before) || !short {
            continue;
        }
        let ends = |w: Option<&Lexeme>| {
            w.is_none_or(|w| [",", "and", "at", "&"].contains(&w.word.as_str()))
        };
        // "Hide RJ V. Remove the music" asks for two things.
        let goes_on = ends(Some(next))
            || capital(next)
                && (ends(words.get(i + 2))
                    || crate::hide::first_name(&next.raw)
                    || known(&words[i + 1..]).0 == Known::Nothing);
        if goes_on {
            let stop = words.remove(i);
            words[i - 1].after = format!(".{}", stop.after);
            words[i - 1].signs.clear();
        }
    }
}

/// "waaay" and "sooo" as they are spelled.
fn unstretched(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut letters = word.chars().peekable();
    while let Some(c) = letters.next() {
        let mut long = 1;
        while c.is_alphabetic() && letters.peek() == Some(&c) {
            letters.next();
            long += 1;
        }
        out.extend(std::iter::repeat_n(c, if long == 2 { 2 } else { 1 }));
    }
    out
}

/// Puts signs that are no words behind the last word.
fn behind(out: &mut [Lexeme], signs: &str) {
    if let Some(last) = out.last_mut() {
        last.after.push_str(signs);
    }
}

/// The words of `range` as they were typed, with every sign between them and an opening bracket
/// before them, but without the comma or the full stop that ends them.
pub(super) fn as_typed(words: &[Lexeme], range: std::ops::Range<usize>) -> String {
    let before = range.start.checked_sub(1).map(|i| words[i].after.as_str());
    let open = before.and_then(|after| after.rsplit_once(char::is_whitespace));
    let mut text = open.map_or("", |(_, sign)| sign).to_string();
    for word in &words[range] {
        let quote = if word.quoted { "\"" } else { "" };
        for part in [quote, &word.raw, quote, &word.after] {
            text.push_str(part);
        }
    }
    let text = text.trim().trim_end_matches([',', ';', ':']).trim_end();
    // "Wait..." and "the U.S." keep theirs, and so does the second of "Bigger. Stronger."
    let full_stop = |text: &str| {
        let last = text.split_whitespace().last().unwrap_or_default();
        !last.contains('.') && !text.contains(". ")
    };
    let bare = text.strip_suffix('.').filter(|bare| full_stop(bare));
    bare.unwrap_or(text).to_string()
}

/// What makes a question of a request: "can you add a title Moon facts?"
const POLITE: [&str; 8] = [
    "can", "could", "would", "will", "pwede", "pwedeng", "puwede", "puwedeng",
];

/// [`as_typed`] for the screen, where the sign that ends a line belongs to it: "What is GOLD?".
fn on_screen(words: &[Lexeme], range: std::ops::Range<usize>) -> String {
    let mut text = as_typed(words, range.clone());
    let signs = words[range.clone()].last().map_or("", |w| w.signs.as_str());
    let signs = signs.trim_end_matches([',', ';', ':']);
    // "Can you add a title Moon facts?" asks VeeCut and not the people who watch.
    let polite = words[..range.start]
        .iter()
        .any(|w| POLITE.contains(&w.word.as_str()));
    let asks = ASKED.contains(&words[range.start].word.as_str());
    let ends = signs.contains(['!', '…'])
        || signs.ends_with("..")
        || signs.contains('?') && (asks || !polite);
    if ends && !text.ends_with(signs) {
        text.push_str(signs);
    }
    text
}

fn push_word(out: &mut Vec<Lexeme>, raw: &str) {
    // "music ?"
    if raw.contains('?') && raw.trim_matches(['?', '!']).is_empty() {
        if let Some(last) = out.last_mut() {
            last.tail = Some('?');
        }
        return behind(out, raw);
    }
    let push = |out: &mut Vec<Lexeme>, raw: &str, word: String, tail: Option<char>, after: &str| {
        out.push(Lexeme {
            raw: raw.to_string(),
            word,
            quoted: false,
            tail,
            signs: String::new(),
            after: after.to_string(),
        });
    };
    let outside = |c: char| ",;.!?()[]…".contains(c);
    // What follows a quote is a part of its own: 'Add a title "Day 1". Keep the rest.'
    let ends = raw.contains([',', ';', '.', '!', '…']) && raw.trim_matches(outside).is_empty();
    if ends && out.last().is_some_and(|last| last.quoted) {
        return push(out, raw, ",".into(), None, "");
    }
    let asked = raw.ends_with(['?', '!']) && raw.contains('?');
    let asked = asked.then_some('?');
    let inside = raw.trim_start_matches(outside);
    behind(out, &raw[..raw.len() - inside.len()]);
    let body = inside.trim_end_matches(outside);
    let signs = &inside[body.len()..];
    let (body, colon) = match body.strip_suffix(':') {
        Some(body) => (body, true),
        None => (body, false),
    };
    // An emoji alone says nothing.
    let body = if body.is_ascii() || body.contains(char::is_alphanumeric) {
        body
    } else {
        behind(out, body);
        ""
    };
    if !body.is_empty() {
        let lower = unstretched(&body.to_lowercase());
        // "30-second", "slow-mo" and "i-cut" are two words; "0:05-0:10" is a range.
        let dashed = lower.contains(['-', '–', '/']) && !lower.contains('.');
        if dashed {
            let ranged = lower.chars().next().is_some_and(|c| c.is_ascii_digit())
                && lower
                    .split(['-', '–'])
                    .all(|part| super::parse_seconds(part).is_some());
            for (i, piece) in body.split_inclusive(['-', '–', '/']).enumerate() {
                let part = piece.trim_end_matches(['-', '–', '/']);
                let sign = &piece[part.len()..];
                if i > 0 && ranged {
                    push(out, "-", "-".into(), None, "");
                }
                if part.is_empty() {
                    behind(out, sign);
                    continue;
                }
                let tail = if sign.is_empty() { asked } else { Some('-') };
                let sign = if ranged { "" } else { sign };
                push(out, part, part.to_lowercase(), tail, sign);
            }
        } else {
            push(out, body, lower, asked, "");
        }
    }
    if colon {
        push(out, ":", ":".into(), None, "");
    }
    // The stop of "J.R. Velasco" ends nothing.
    let short = signs == "." && body.contains('.') && crate::hide::initials(body);
    if signs.contains([',', ';', '.', '!', '?', '…']) && !body.is_empty() && !short {
        if let Some(last) = out.last_mut() {
            last.signs = signs.to_string();
        }
        push(out, signs, ",".into(), None, "");
    } else {
        behind(out, signs);
    }
}

/// What the words at the start of a request are.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Known {
    Meaning(&'static str),
    /// It carries no meaning of its own.
    Small,
    Nothing,
}

/// The meaning at the start of `words` and how many of them it takes. Nothing for filling words,
/// the word itself when it is unknown.
fn meaning(words: &[Lexeme]) -> (Option<String>, usize) {
    match known(words) {
        (Known::Meaning("ASIDE" | "DISLIKE") | Known::Small, used) => (None, used),
        (Known::Meaning(meaning), used) => (Some(meaning.to_string()), used),
        (Known::Nothing, used) => (Some(words[0].word.clone()), used),
    }
}

/// Every meaning in `words`, and the words that have none here.
pub(super) fn meanings(words: &[Lexeme]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut i = 0;
    while i < words.len() {
        let (meaning, used) = meaning(&words[i..]);
        found.extend(meaning);
        i += used;
    }
    settle(&mut found);
    found
}

/// "Lower" is a volume for music, and a place for what is on the picture. By itself it could be
/// both, and stays as it is.
fn settle(meanings: &mut BTreeSet<String>) {
    const PLACED: [&str; 11] = [
        "MOVE", "CAPTION", "LYRIC", "TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD", "STICKER",
        "PICTURE", "BROLL",
    ];
    const HEARD: [&str; 7] = [
        "MUSIC",
        "VOICE",
        "SOUND",
        "AUDIO",
        "VOLUME",
        "NOISE",
        "VOICEOVER",
    ];
    if !meanings.contains("LOWER") {
        return;
    }
    let way = if PLACED.iter().any(|thing| meanings.contains(*thing)) {
        "LOWERPLACE"
    } else if HEARD.iter().any(|thing| meanings.contains(*thing)) {
        "QUIETER"
    } else {
        return;
    };
    meanings.remove("LOWER");
    meanings.insert(way.into());
}

pub(super) fn known(words: &[Lexeme]) -> (Known, usize) {
    let dictionary = &*DICTIONARY;
    // Room for a few particles inside the longest form.
    let plain: Vec<&str> = words
        .iter()
        .take_while(|w| !w.quoted)
        .take(dictionary.longest + 3)
        .map(|w| w.word.as_str())
        .collect();
    for n in (1..=plain.len()).rev() {
        if let Some(meaning) = dictionary.forms.get(&form(&plain[..n])) {
            // "Ang ingay" is a complaint by itself; "ang ingay ng aircon" names the noise.
            let longer = |k: &usize| dictionary.forms.contains_key(&form(&plain[1..=*k]));
            if n > 1 && FILLING.contains(&plain[0]) && (n..plain.len()).any(|k| longer(&k)) {
                return (Known::Small, 1);
            }
            return (Known::Meaning(meaning), n);
        }
    }
    let word = words[0].word.as_str();
    if FILLING.contains(&word) {
        return (Known::Small, 1);
    }
    for prefix in PREFIXES {
        if let Some(root) = word.strip_prefix(*prefix).filter(|r| r.len() >= 3)
            && let Some(meaning) = dictionary.forms.get(&vec![stem(root)])
        {
            return (Known::Meaning(meaning), 1);
        }
    }
    (Known::Nothing, 1)
}

/// Reads slips of the finger as the word they are close to: "titel", "akward". `known` tells the
/// names of files and styles and what is said in the video, which are never slips.
pub(super) fn corrected(mut lexemes: Vec<Lexeme>, known: impl Fn(&str) -> bool) -> Vec<Lexeme> {
    // "Speed up the parts were nobody talks"
    let parts = ["part", "parts", "bit", "bits", "moment", "moments"];
    for i in 1..lexemes.len() {
        if lexemes[i].word == "were" && parts.contains(&lexemes[i - 1].word.as_str()) {
            lexemes[i].word = "where".into();
        }
    }
    for lexeme in lexemes.iter_mut().filter(|l| !l.quoted) {
        // "Pedro" is no slip of "pero".
        if !known(&lexeme.word)
            && !crate::hide::first_name(&lexeme.raw)
            && let Some(word) = misspelled(&lexeme.word)
        {
            lexeme.word = word.to_string();
        }
    }
    lexemes
}

/// The one known word that `word` is a slip away from.
fn misspelled(word: &str) -> Option<&'static str> {
    let long = word.chars().count();
    let words = &DICTIONARY.words;
    let root = |prefix| {
        word.strip_prefix(prefix)
            .is_some_and(|r| words.contains_key(&stem(r)))
    };
    // "Tinanggal" is no slip of "tanggal": it tells what was done.
    let done = long >= 5
        && word.is_ascii()
        && &word[1..3] == "in"
        && words.contains_key(&stem(&[&word[..1], &word[3..]].concat()));
    if long < 5
        || done
        || RIGHT.contains(&word)
        || word.chars().any(|c| !c.is_alphabetic())
        || words.contains_key(&stem(word))
        || PREFIXES.iter().any(root)
    {
        return None;
    }
    let slips = if long >= 8 { 2 } else { 1 };
    let letters = |word: &str| {
        let mut letters: Vec<char> = word.chars().collect();
        letters.sort_unstable();
        letters
    };
    let typed = letters(word);
    let (mut found, mut swapped, mut several) = (None, None, false);
    for (stem, known) in words {
        // Plurals and endings are typed wrong too.
        let many = format!("{known}s");
        let forms = [*known, stem.as_str(), many.as_str()];
        let near = |form: &str| {
            form.chars().next() == word.chars().next() && distance(form, word) <= slips
        };
        if known.len() < 4 || !forms.into_iter().any(near) {
            continue;
        }
        // Two letters in the wrong order is the likeliest slip of all.
        if forms.into_iter().any(|form| letters(form) == typed) {
            swapped = Some(*known);
        }
        several |= found.replace(*known).is_some();
    }
    swapped.or(found.filter(|_| !several))
}

/// Whether words want something done.
#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Asks,
    /// "Do we need music?" wants an answer.
    Wonders,
    /// "The music is ok now", "gusto ko yung music", "we added captions"
    Tells,
}

/// The mood of a request. Its meanings alone do not show it, because they leave the small words
/// out. `listed`: the verb before it is also for these words, as in "add captions and the music".
fn mood(words: &[Lexeme], listed: bool) -> Mood {
    let word = |i: usize| match words.get(i) {
        Some(w) if !w.quoted => w.word.as_str(),
        _ => "",
    };
    let is = |i: usize, list: &[&str]| list.contains(&word(i));
    let people = |i: usize| is(i, &["i", "we", "you", "u", "they", "he", "she"]);
    // The next word that says something: "gusto ko po talaga yung …"
    let past_softeners = |from: usize| (from..words.len()).find(|&i| !is(i, SOFTENERS));
    let first = (0..words.len()).find(|&i| !is(i, OPENERS)).unwrap_or(0);
    let last_asks = words.last().is_some_and(|w| w.tail == Some('?'));
    let mut wonders = match word(first) {
        "is" | "are" | "was" | "were" | "does" | "did" | "has" | "am" | "isn't" | "aren't"
        | "doesn't" => true,
        // "Do the cinematic thing" is no question, and "have the clips change on the beat" neither.
        "do" => people(first + 1) || is(first + 1, &["the", "my", "these", "those"]) && last_asks,
        "have" => people(first + 1),
        "should" => people(first + 1) || is(first + 1, &["it", "there"]),
        _ => false,
    };
    let (mut asks, mut deeds) = (false, false);
    let (mut tells, mut complains, mut likes, mut fond) = (false, false, false, false);
    // How many things are said, whether one of them is there already or says how something is.
    let (mut things, mut there, mut quality) = (0, false, false);
    let mut i = 0;
    while i < words.len() {
        let here = word(i);
        // "I just added music"
        let before = (0..i).rev().find(|&k| !is(k, &["just", "also"]));
        let after = |list: &[&str]| before.is_some_and(|k| is(k, list));
        let dashed = i > 0 && words[i - 1].tail == Some('-');
        let (found, used) = match words[i].quoted {
            true => (Known::Nothing, 1),
            false => known(&words[i..]),
        };
        let next = i + used;
        match found {
            Known::Nothing => things += 1,
            Known::Small => match here {
                "ba" | "bang" => {
                    wonders |= !words.iter().any(|w| {
                        ["pwede", "pwedeng", "puwede", "puwedeng"].contains(&w.word.as_str())
                    });
                }
                "gustong" if word(next) == "gusto" => {}
                // "Gusto ko ng music" wants some; "gusto ko yung music" likes what is there.
                "gusto" => match past_softeners(next) {
                    Some(k) if is(k, DEFINITE) => fond = true,
                    _ => asks = true,
                },
                "may" if people(next) => asks = true,
                "like" => {
                    likes |= before.is_some_and(people) || i == first && !is(next, &["a", "an"]);
                }
                "ok" | "okay" => {
                    let predicate = ["na", "lang", "naman", "pa", "din", "rin"];
                    likes |= i >= first || is(next, &predicate) || is(next, DEFINITE);
                }
                "nice" => likes |= !after(&["a", "an", "some", "ng"]),
                "it's" | "its" if after(&["so"]) => {}
                _ if WISHES.contains(&here) => asks = true,
                _ => tells |= TELLS.contains(&here),
            },
            Known::Meaning("ASIDE") => asks |= WISHES.contains(&here),
            // "Take off the grain and the glow i dont like it"
            Known::Meaning("DISLIKE") => likes |= !listed,
            Known::Meaning(meaning) => {
                things += 1;
                let named = before.is_some_and(|k| {
                    is(k, DEFINITE)
                        || is(k, &["the", "my"])
                        || word(k) == "mga" && k > 0 && is(k - 1, DEFINITE)
                });
                let added = ADDED.contains(&meaning);
                there |= named && added;
                // "Ang cute ng sticker"
                tells |= added && i > 2 && word(i - 1) == "ng" && word(i - 3) == "ang";
                quality |= QUALITIES.contains(&meaning);
                // "The captions are covering my face"
                let covers = ["cover", "natatakpan", "tinatakpan"];
                let wrong = used > 1
                    && COMPLAINS.contains(&here)
                    && (here != "looks" || ["BRIGHT", "VIVID"].contains(&meaning))
                    || meaning == "OFFFACE" && covers.iter().any(|verb| here.starts_with(verb));
                complains |= wrong || FAULTS.contains(&here) || meaning == "NOISE";
                tells |= here == "looks" && !wrong
                    || here == "sounds"
                        && (word(next) == "like" || after(&["it", "voice", "boses", "audio"]));
                // "Malakas yung music", "malaki masyado", "maikli na", "kinda dark"
                let state = used == 1 && (STATES.contains(&here) || here.ends_with('y'));
                let much = [
                    "bit", "kinda", "very", "really", "pretty", "quite", "super", "medyo",
                ];
                tells |= state
                    && !FAULTS.contains(&here)
                    && here != "steady"
                    && match past_softeners(next) {
                        _ if after(&much) => true,
                        Some(k) => is(k, DEFINITE) || is(k, &["masyado"]),
                        None => is(next, &["na", "lang", "naman", "pa"]),
                    };
                // "I added music", "we cut the pauses". "I cut mo" is Tagalog and asks for it, and
                // "i mute" is one form for that.
                let verb = if here == "i" { word(i + 1) } else { here };
                let past = verb.ends_with("ed") && verb != "speed";
                let somebody = |k: usize| people(k) || k == first && word(k) == "it";
                let english = is(next, &["the", "my", "a", "an", "all", "some", "out"]);
                let done = before.is_some_and(somebody)
                    && !dashed
                    && (past || !after(&["i"]) || used == 1 && english)
                    || here == "i" && past
                    || dashed && after(&["na", "nag", "in"])
                    || here.starts_with("nag") && here != "nag";
                if DEEDS.contains(&meaning) {
                    let noun = [
                        "the", "a", "an", "my", "some", "any", "these", "those", "mga", "ng",
                    ];
                    let noun = used == 1 && (after(&noun) || after(DEFINITE));
                    let is_so = after(&["is", "are", "r", "its", "it's", "im", "i'm"]);
                    // "Music added"; "blurred yung gilid" is how it should be.
                    if done || is_so || used == 1 && past && meaning != "HIDE" {
                        tells = true;
                    } else {
                        deeds |= !noun;
                    }
                } else {
                    tells |= done && past;
                }
            }
        }
        i = next;
    }
    let told = likes
        || tells && !complains
        // "Gusto ko yung captions na malaki" and "… yung video na mas maikli" do ask for something.
        || things == 1 && !quality && (fond || there && !listed);
    if wonders || last_asks && !asks && !deeds {
        Mood::Wonders
    } else if told && !asks && !deeds {
        Mood::Tells
    } else {
        Mood::Asks
    }
}

/// What a clause says: its meanings and its values.
#[derive(Clone, Debug, Default)]
struct Clause {
    meanings: BTreeSet<String>,
    slots: Vec<Slot>,
}

impl Clause {
    /// Whether it names no value at all.
    fn is_all(&self) -> bool {
        self.slots.iter().all(|slot| *slot == Slot::Piece)
    }
}

/// How the words of one request are read. The later ways are for what the usual one has no use for.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Usual,
    /// A title goes on to the last word: "10 tips in 60 seconds".
    AllText,
    /// "Add an arrow" names a sticker without saying so.
    Sticker,
}

/// What a next request with nothing of its own to be about goes on with after `step`. `back`: it
/// points back, as "it" does.
fn topic(step: &Match, back: bool) -> Option<&'static str> {
    let of = step.inputs.get("of").map(String::as_str);
    match (step.action, of) {
        ("add_captions" | "caption_style" | "caption_size", None) if back => Some("CAPTION"),
        ("move", _) if back && step.inputs.get("what").is_some_and(|w| w == "captions") => {
            Some("CAPTION")
        }
        // Nobody who adds music and then wants it lower means the whole video.
        ("add_music", _) | ("volume", Some("music")) => Some("MUSIC"),
        ("add_sounds", _) | ("volume", Some("sounds")) if back => Some("SOUND"),
        ("voice_over" | "voice_effect", _) | ("volume", Some("voice")) if back => Some("VOICE"),
        _ => None,
    }
}

pub(super) struct Reader<'a> {
    pub scene: &'a Scene<'a>,
    /// Inputs given beside the words.
    given: &'a Inputs,
    said: OnceCell<Option<Said>>,
    styles: OnceCell<Vec<(String, String)>>,
    files: OnceCell<Vec<(String, String, AssetKind)>>,
    /// What a request says is said, and nobody says.
    pub unsaid: RefCell<Option<String>>,
}

/// What typed words ask for, in order. Empty when a word of them has no use.
pub fn understand(text: &str, scene: &Scene) -> Vec<Match> {
    Reader::new(scene, &Inputs::new()).text(text)
}

/// [`understand`] for words with inputs beside them, as in `"blur the background" from=16 to=26`.
/// An input stands in for what the words leave out, goes to the one action that takes it, and wins
/// over what the words say.
pub fn understand_with(text: &str, given: &Inputs, scene: &Scene) -> Result<Vec<Match>> {
    let reader = Reader::new(scene, given);
    let mut steps = reader.text(text);
    if steps.is_empty() {
        return Ok(steps);
    }
    for (id, value) in given {
        let takes = |step: &&mut Match| {
            let action = find(step.action).expect("listed");
            action.inputs.iter().any(|input| input.id == id)
        };
        let mut fits: Vec<&mut Match> = steps.iter_mut().filter(takes).collect();
        let step = match fits.as_mut_slice() {
            [one] => one,
            [] => {
                let actions = steps.iter().filter_map(|step| find(step.action));
                let why: Vec<String> = actions.map(|a| super::inputs::unknown(a, id)).collect();
                bail!(why.join(" "));
            }
            several => {
                let names: Vec<&str> = (several.iter())
                    .map(|step| find(step.action).expect("listed").name)
                    .collect();
                bail!(
                    "{id:?} could be for {}. Ask for one at a time.",
                    names.join(" or for ")
                );
            }
        };
        // The words of a moment and its time say the same thing twice.
        let other: &[&str] = match id.as_str() {
            "from" | "to" | "at" => &["phrase"],
            "phrase" => &["from", "to", "at"],
            _ => &[],
        };
        step.inputs
            .retain(|known, _| given.contains_key(known) || !other.contains(&known.as_str()));
        step.inputs.insert(id.clone(), value.clone());
    }
    Ok(steps
        .into_iter()
        .map(|step| reader.matched(step.action, step.inputs))
        .collect())
}

/// "Bigger captions" and not "Caption size, bigger": the inputs an action is better called by, and
/// what it is called then.
fn phrase(action: &Action, inputs: &Inputs) -> Option<(&'static [&'static str], String)> {
    let label = |id: &str| {
        let value = inputs.get(id)?;
        let input = action.inputs.iter().find(|input| input.id == id)?;
        match input.kind {
            InputKind::Choice { options, .. } => {
                options.iter().find(|(id, _)| id == value).map(|o| o.1)
            }
            _ => None,
        }
    };
    let none = |id: &str| inputs.get(id).is_some_and(|value| value == "none");
    let one = |id: &str, of: &str| Some(format!("{} {of}", label(id)?));
    let titles = inputs.get("of").is_some_and(|of| of == "titles");
    let words = if titles { "titles" } else { "captions" };
    let (said, words): (&[&str], _) = match action.id {
        "caption_size" => (&["size", "of"], one("size", words)?),
        "caption_style" if inputs.contains_key("style") => (&["style", "of"], one("style", words)?),
        "caption_style" if titles => (&["of"], "Title style".into()),
        "punch_ins" if ["at", "phrase"].iter().any(|id| inputs.contains_key(*id)) => {
            (&[], "Zoom in".into())
        }
        "resize" if inputs.contains_key("what") => {
            let (what, size) = (label("what")?.to_lowercase(), label("size")?.to_lowercase());
            (&["what", "size"], format!("Make the {what} {size}"))
        }
        "remove" => (
            &["what"],
            format!("Remove {}", label("what")?.to_lowercase()),
        ),
        "change_text" => (
            &["what"],
            format!("Change {}", label("what")?.to_lowercase()),
        ),
        "move" => {
            let to = match inputs.get("to")?.as_str() {
                "higher" => "up".to_string(),
                "lower" => "down".to_string(),
                "clear" => "off the face".to_string(),
                to => format!("to the {to}"),
            };
            let what = label("what")?.to_lowercase();
            (&["what", "to"], format!("Move {what} {to}"))
        }
        "change_shape" if inputs.get("shape").is_some_and(|shape| shape == "4:5") => {
            (&["shape"], "Make it fit the feed".into())
        }
        "change_shape" => {
            let shape = label("shape")?.to_lowercase();
            (&["shape"], format!("Make it {shape}"))
        }
        "colors" => (&["change"], label("change")?.into()),
        "effect" if none("effect") => (&["effect"], "Remove the effects".into()),
        "effect" => (&["effect"], one("effect", "effect")?),
        "filter" if none("look") => (&["look"], "Remove the filter".into()),
        "filter" => {
            let look = serde_json::from_value(inputs.get("look")?.as_str().into());
            (&["look"], look.map(|look: FilterLook| look.words()).ok()?)
        }
        "mute" => {
            let what = label("of")?.to_lowercase();
            let what = match what.as_str() {
                "everything" | "the video" => what,
                _ => format!("the {what}"),
            };
            let on = inputs.get("sound").is_some_and(|sound| sound == "on");
            let verb = if on { "Unmute" } else { "Mute" };
            (&["of", "sound"], format!("{verb} {what}"))
        }
        "transition" if none("kind") => (&["kind"], "Remove the transitions".into()),
        "transition" => (&["kind"], one("kind", "transition")?),
        "voice_effect" if none("effect") => (&["effect"], "Remove the voice effect".into()),
        "voice_effect" => (&["effect"], one("effect", "voice")?),
        "volume" => {
            let (what, change) = (label("of")?, label("change")?);
            let words = match what {
                "Everything" => format!("{what} {}", change.to_lowercase()),
                _ => format!("{change} {}", what.to_lowercase()),
            };
            (&["of", "change"], words)
        }
        _ => return None,
    };
    Some((said, words))
}

impl<'a> Reader<'a> {
    pub(super) fn new(scene: &'a Scene<'a>, given: &'a Inputs) -> Self {
        Reader {
            scene,
            given,
            said: OnceCell::new(),
            styles: OnceCell::new(),
            files: OnceCell::new(),
            unsaid: RefCell::new(None),
        }
    }

    pub(super) fn text(&self, text: &str) -> Vec<Match> {
        let lexemes = lex(text);
        let mut words = lexemes.iter().map(|l| l.word.as_str());
        let first = words.find(|word| !OPENERS.contains(word));
        let asks = first.is_none_or(|word| QUESTIONS.contains(&word));
        if lexemes.len() > 60 || asks && !says_when(&lexemes) {
            return Vec::new();
        }
        let about_stickers = lexemes.iter().any(is_sticker);
        let lexemes = corrected(lexemes, |word| {
            let holds = |name: &str| name.split(' ').any(|part| part == word);
            self.files().iter().any(|(name, ..)| holds(name))
                || self
                    .styles()
                    .iter()
                    .any(|(id, short)| holds(short) || id == word)
                || self.says(word)
                || shown(self.scene, word)
                || about_stickers && stickers::find(word).is_some()
        });
        let lexemes = all_but(lexemes);
        // Why someone wants it changes nothing: "bigger captions because my mom can't read them".
        let because =
            |l: &Lexeme| !l.quoted && ["because", "cuz", "coz", "bc"].contains(&l.word.as_str());
        let reason = lexemes.iter().skip(1).position(because);
        let mut lexemes = &lexemes[..reason.map_or(lexemes.len(), |at| at + 1)];
        let found = self.sentence(lexemes);
        if !found.is_empty() {
            return found;
        }
        // Nor does what it is good for: "save only the sound so I can post it", "para mas mabilis".
        let purpose = |i: &usize| {
            let next = lexemes.get(i + 1).map_or("", |l| l.word.as_str());
            match lexemes[*i].word.as_str() {
                _ if lexemes[*i].quoted => false,
                "so" => [
                    "i", "that", "people", "ppl", "they", "we", "everyone", "my", "no", "the",
                    "it", "its", "it's",
                ]
                .contains(&next),
                "para" => !["sa", "kay", "to", ""].contains(&next),
                "kasi" | "kase" | "kc" | "kasing" | "dahil" | "since" | "cause" => !next.is_empty(),
                _ => false,
            }
        };
        // What follows it may ask for more: "flip it so I face left and add a filter".
        let last = |i: &usize| {
            let more = |l: &Lexeme| !l.quoted && JOINS.contains(&l.word.as_str());
            let rest = lexemes[i + 1..].iter().rev().skip_while(|l| l.word == ",");
            !rest.into_iter().any(more)
        };
        if let Some(mut at) = (2..lexemes.len()).find(purpose).filter(last) {
            // "Kasi" stands inside its clause: "make it sharper, ang labo kasi".
            if lexemes[at].word.starts_with('k') {
                let pause = lexemes[..at].iter().rposition(|l| l.word == ",");
                at = pause.filter(|at| *at > 0).unwrap_or(at);
            }
            lexemes = &lexemes[..at];
            let found = self.sentence(lexemes);
            if !found.is_empty() {
                return found;
            }
        }
        match self.asked(lexemes) {
            Some(asked) => self.sentence(&asked),
            None => Vec::new(),
        }
    }
}

const VERBS: [&str; 6] = ["REMOVE", "TRIM", "ADD", "MAKE", "USE", "HIDE"];
/// Verbs that take something away.
const AWAY: [&str; 2] = ["REMOVE", "TRIM"];

/// Besides [`WISHES`]: a part with one of them is no story.
const NO_STORY: [&str; 7] = ["mo", "nyo", "niyo", "let", "only", "until", "till"];
/// Besides [`TELLS`]: words that tell how something is or was, when nothing in the part is a wish.
const STORY: [&str; 22] = [
    "was", "were", "am", "ive", "i've", "looks", "look", "sounds", "sound", "feels", "has", "had",
    "got", "keeps", "goes", "did", "forgot", "filmed", "ako", "kasi", "kase", "eh",
];

impl Reader<'_> {
    /// The words without the parts that only tell about the video: "clean up the hiss, my room is
    /// noisy". Such a part asks for nothing and says nothing the rest does not. None without one.
    fn asked(&self, lexemes: &[Lexeme]) -> Option<Vec<Lexeme>> {
        let parts = || {
            lexemes
                .split(|l| l.word == "," && !l.quoted)
                .filter(|p| !p.is_empty())
        };
        let known = |part: &[Lexeme]| -> Option<Clause> {
            let mut clause = Clause::default();
            self.collect(part, &mut clause)?;
            clause
                .meanings
                .retain(|m| m.starts_with(char::is_uppercase));
            Some(clause)
        };
        let tells = |part: &[Lexeme]| {
            let has = |words: &[&str]| part.iter().any(|l| words.contains(&l.word.as_str()));
            let told = has(TELLS) || has(&STORY);
            // "Hide Ana Cruz, May Santos": left out, she would stay readable without a word.
            let name = part.iter().all(|l| l.raw.starts_with(char::is_uppercase));
            !part.iter().any(|l| l.quoted) && told && !name && !has(WISHES) && !has(&NO_STORY)
        };
        // "Blur the top right corner, my email shows" says why, in words of any kind.
        let shows = |part: &[Lexeme]| {
            let seen = ["shows", "showing", "visible", "kita", "nakikita"];
            let is_seen = |l: &Lexeme| seen.contains(&l.word.as_str());
            let rest: Vec<Lexeme> = part.iter().filter(|l| !is_seen(l)).cloned().collect();
            rest.len() < part.len()
                && !rest
                    .iter()
                    .any(|l| l.quoted || WISHES.contains(&l.word.as_str()))
                && mood(&rest, false) != Mood::Wonders
                && known(&rest).is_none_or(|clause| {
                    clause.slots.is_empty()
                        && !clause.meanings.iter().any(|m| DEEDS.contains(&m.as_str()))
                })
        };
        let (mut kept, mut told) = (Vec::new(), Vec::new());
        for part in parts() {
            if shows(part) {
                told.push(Clause::default());
            } else if tells(part) {
                told.push(known(part)?);
            } else {
                kept.extend_from_slice(part);
                kept.push(lexemes.iter().find(|l| l.word == ",").cloned()?);
            }
        }
        kept.pop();
        if told.is_empty() || kept.is_empty() {
            return None;
        }
        let mut said = known(&kept)?.meanings;
        // Night, film and winter only name a look beside the word filter.
        said.extend(asks::TINTS.iter().map(|(word, _)| (*word).to_string()));
        said.extend(["NIGHT", "STYLE", "TALKING", "BIT"].map(String::from));
        let nothing_new = |story: &Clause| {
            story.meanings.is_subset(&said)
                && story
                    .slots
                    .iter()
                    .all(|s| matches!(s, Slot::Here | Slot::This(_) | Slot::Piece))
        };
        told.iter().all(nothing_new).then_some(kept)
    }

    /// Everything one sentence asks for.
    fn sentence(&self, lexemes: &[Lexeme]) -> Vec<Match> {
        // Where one request may end and the next begin. "1 minute and 30 seconds" is one time.
        let mut within = 0;
        let mut parts: Vec<std::ops::Range<usize>> = Vec::new();
        let mut from = 0;
        for (i, lexeme) in lexemes.iter().enumerate() {
            if let Some((_, used)) = self.time(&lexemes[i..]) {
                within = within.max(i + used);
            }
            // "at 0:05" is a time; the Tagalog "at" joins two requests. "Bigger captions: …" goes
            // on, and "title: …" says what the title is.
            let word = lexeme.word.as_str();
            let joins = i >= within
                && !lexeme.quoted
                && (JOINS.contains(&word)
                    || BUTS.contains(&word)
                    || word == ":" && !takes_text(&lexemes[from..i]))
                && (word != "at"
                    || lexemes.get(i + 1).is_some_and(|next| {
                        !next.word.starts_with(|c: char| c.is_ascii_digit())
                            && !["the", "most", "least"].contains(&next.word.as_str())
                    }));
            if joins {
                if i > from {
                    parts.push(from..i);
                }
                from = i + 1;
            }
        }
        if from < lexemes.len() {
            parts.push(from..lexemes.len());
        }
        // "Add music not too loud" says how far it goes in the same breath, and so does "cut “…”
        // with at most two seconds extra".
        let parts: Vec<std::ops::Range<usize>> = (parts.into_iter())
            .flat_map(|part| {
                let held = |i: &usize| {
                    let rest = &lexemes[*i..part.end];
                    let word = lexemes[*i].word.as_str();
                    limits::NOT.contains(&word) && limits::limit(rest).is_some()
                        || word == "with" && limits::spares(rest, &lexemes[..*i])
                };
                match (part.start + 1..part.end).find(held) {
                    Some(at) => vec![part.start..at, at..part.end],
                    None => vec![part],
                }
            })
            .collect();
        // What only protects the rest asks for nothing.
        let spares = |part: &std::ops::Range<usize>| {
            limits::spares(&lexemes[part.clone()], &lexemes[..part.start])
        };
        if parts.len() > 1
            && let Some(part) = parts.iter().find(|part| spares(part))
        {
            return self.sentence(&[&lexemes[..part.start], &lexemes[part.end..]].concat());
        }
        if parts.is_empty() || parts.len() > 12 {
            return Vec::new();
        }
        let mut found = self.requests(lexemes, &parts, false);
        if found.is_empty() {
            found = self.requests(lexemes, &parts, true);
        }
        // "Too long, 20 seconds max" asks once: the one that says more stays.
        let says_less = |a: &Match, b: &Match| {
            a.action == b.action
                && a.inputs
                    .iter()
                    .all(|(id, value)| b.inputs.get(id) == Some(value))
        };
        for i in (0..found.len()).rev() {
            let repeated = found.iter().enumerate().any(|(j, other)| {
                j != i && says_less(&found[i], other) && (j < i || !says_less(other, &found[i]))
            });
            if repeated {
                found.remove(i);
            }
        }
        // "Take out the background noise, it's so loud" is about the noise.
        if found.iter().any(|m| m.action == "clean_voice") {
            let quieter = Inputs::from([("change".to_string(), "quieter".to_string())]);
            found.retain(|m| m.action != "volume" || m.inputs != quieter);
        }
        // "Bigger captions: set the caption size to 0.056" asks for one size.
        if found.iter().any(|m| m.inputs.contains_key("height")) {
            found.retain(|m| m.action != "caption_size" || m.inputs.contains_key("height"));
        }
        // Whole shots go first, so that the ones that stay end up on the beat.
        if let Some(beat) = found.iter().position(|m| m.action == "cut_to_beat")
            && let Some(short) = found.iter().position(|m| m.action == "make_shorter")
            && beat < short
        {
            let short = found.remove(short);
            found.insert(beat, short);
        }
        // "Take the filter off, back to how it was" does not throw the whole edit away.
        if found.iter().skip(1).any(|m| m.action == "start_over") {
            return Vec::new();
        }
        // "Make it vertical, don't crop it" is one change.
        if let Some(at) = found.windows(2).position(|pair| {
            pair[0].action == "change_shape"
                && !pair[0].inputs.contains_key("fill")
                && pair[1].action == "fill_sides"
                && pair[1].inputs.is_empty()
        }) {
            found.remove(at + 1);
            let mut inputs = std::mem::take(&mut found[at].inputs);
            inputs.insert("fill".into(), "whole".into());
            found[at] = self.matched("change_shape", inputs);
        }
        // Several parts go from the last to the first, so that the times stay what was meant.
        let begins = |m: &Match| {
            let from = m.inputs.get("from");
            from.and_then(|t| super::parse_seconds(t)).unwrap_or(0.0)
        };
        let cuts = |m: &&Match| m.action == "cut_part";
        let mut parts: Vec<Match> = found.iter().filter(cuts).cloned().collect();
        parts.sort_by(|a, b| begins(b).total_cmp(&begins(a)));
        let places = found.iter_mut().filter(|m| m.action == "cut_part");
        for (place, part) in places.zip(parts) {
            *place = part;
        }
        found
    }

    /// As many separate requests as make sense, each of one or more neighbouring parts. `loose`
    /// also takes "karaoke captions and bigger", where nothing says what should be bigger.
    fn requests(
        &self,
        lexemes: &[Lexeme],
        parts: &[std::ops::Range<usize>],
        loose: bool,
    ) -> Vec<Match> {
        let n = parts.len();
        // "Make it slow, then fast" is one change that says as much as three, unless it is read as
        // several speeds.
        let says = |steps: &[Match]| -> usize {
            let ramped = steps.iter().any(|step| step.action == "speed_ramp");
            let speeds = ["speed_ramp", "speed_up", "slow_motion"];
            let speeds = steps
                .iter()
                .filter(|step| speeds.contains(&step.action))
                .count();
            match (ramped, speeds) {
                (true, 1) => steps.len() + 2,
                (true, _) => steps.len() - speeds,
                _ => steps.len(),
            }
        };
        let mut best: Vec<Option<Vec<Match>>> = vec![None; n + 1];
        let mut verbs: Vec<Option<&'static str>> = vec![None; n + 1];
        best[0] = Some(Vec::new());
        for end in 1..=n {
            for start in 0..end {
                let Some(before) = best[start].clone() else {
                    continue;
                };
                let whole = &lexemes[parts[start].start..parts[end - 1].end];
                let joint = match start {
                    0 => &[][..],
                    _ => &lexemes[parts[start - 1].end..parts[start].start],
                };
                let comma = start > 0 && joint.iter().all(|l| l.word == ",");
                // What follows "but" does not go on with the verb before it.
                let but = joint.iter().any(|l| BUTS.contains(&l.word.as_str()));
                let verb = verbs[start].filter(|_| !but);
                let points_back = whole.iter().any(|w| PRONOUNS.contains(&w.word.as_str()));
                let topic = before.last().and_then(|m| topic(m, loose || points_back));
                // First whether it only says how far the step before it goes.
                let limit = limits::limit(whole);
                // "Add music, quieter under my voice" is what music does by itself.
                let does = limit.as_ref().is_some_and(limits::Limit::ducks)
                    && before.last().is_some_and(|step| step.action == "add_music");
                let limit = limit.and_then(|limit| self.held(&before, &limit));
                let limit = limit.map(|held| (held, None));
                let more = match does {
                    true => None,
                    false => self.request(whole, verb, topic, comma),
                };
                let more = more.map(|(found, verb)| ([before, found].concat(), verb));
                for (all, verb) in limit.into_iter().chain(more) {
                    if best[end].as_ref().is_none_or(|b| says(b) < says(&all)) {
                        best[end] = Some(all);
                        verbs[end] = verb.or(verbs[start]);
                    }
                }
            }
        }
        best.pop().flatten().unwrap_or_default()
    }

    /// One request, when it asks for something. A list goes on with the verb before it: "remove the
    /// pauses and the music".
    fn request(
        &self,
        words: &[Lexeme],
        verb: Option<&'static str>,
        topic: Option<&'static str>,
        comma: bool,
    ) -> Option<(Vec<Match>, Option<&'static str>)> {
        if let Some(fix) = self.respelled(words).or_else(|| self.other_voice(words)) {
            return Some((vec![fix], None));
        }
        // "Make a square version too" wants two videos, and an edit is one.
        let also = ["too", "also", "another", "din", "rin"];
        if words.iter().any(|w| also.contains(&w.word.as_str())) && any_meaning(words, &["VERSION"])
        {
            return None;
        }
        let ways = [Way::Usual, Way::AllText, Way::Sticker];
        let mut ways = ways.into_iter().filter_map(|way| self.read(words, way));
        // It starts with its verb, so it is an order, whatever a name in it sounds like.
        if let Some(inputs) = asks::hide_text(self.scene.project, words) {
            return Some((vec![self.matched("hide_text", inputs)], None));
        }
        let found = ways.find_map(|clause| self.matches(clause, verb, topic, comma));
        let Some(found) = found else {
            let found = self.taken_off(words).or_else(|| self.shorter_for(words));
            return found.map(|found| (found, None));
        };
        // "Hook: What happens at the end?" asks the people who watch.
        let theirs = |m: &Match| m.inputs.get("text").is_some_and(|text| text.ends_with('?'));
        let wanted = match mood(words, verb.is_some()) {
            Mood::Asks => true,
            Mood::Wonders => {
                found.0.iter().all(|m| m.action == "check_video") || found.0.iter().any(theirs)
            }
            Mood::Tells => false,
        };
        wanted.then_some(found)
    }

    /// "No sound effects", "undo the blur": what takes off something that is there.
    fn taken_off(&self, words: &[Lexeme]) -> Option<Vec<Match>> {
        let small = |w: &Lexeme| !w.quoted && FILLING.contains(&w.word.as_str());
        let mut words = words
            .iter()
            .skip_while(|w| small(w))
            .cloned()
            .collect::<Vec<_>>();
        let first = words.first_mut().filter(|w| !w.quoted)?;
        if !["no", "undo", "walang", "without"].contains(&first.word.as_str()) {
            return None;
        }
        first.word = "remove".into();
        let found = self.fit(&self.read(&words, Way::Usual)?)?;
        let off = |step: &Match| {
            step.action.starts_with("remove") && step.action != "remove_background"
                || (step.inputs.values())
                    .any(|value| ["none", "off", "whole"].contains(&value.as_str()))
        };
        found.iter().all(off).then_some(found)
    }

    /// The actions with a place for all of a clause, whatever its mood. `topic`: what "it" is.
    fn matches(
        &self,
        clause: Clause,
        verb: Option<&'static str>,
        topic: Option<&'static str>,
        comma: bool,
    ) -> Option<(Vec<Match>, Option<&'static str>)> {
        let own = VERBS
            .into_iter()
            .find(|verb| clause.meanings.contains(*verb));
        let mut alone = self.fit(&clause);
        // "Make it quieter" alone is the whole video, and after "add music" the music.
        let all_sound = alone.as_ref().is_some_and(|found| {
            found[0].action == "volume" && !found[0].inputs.contains_key("of")
        });
        if let Some(topic) = topic
            && (alone.is_none() || all_sound)
        {
            let mut more = clause.clone();
            more.meanings.insert(topic.into());
            let about = self.fit(&more).filter(|found| match topic {
                "CAPTION" => found[0].action.starts_with("caption_") || found[0].action == "move",
                _ => found[0].action == "volume",
            });
            alone = about.or(alone);
        }
        let Some(verb) = verb.filter(|_| own.is_none()) else {
            return alone.map(|found| (found, own));
        };
        let away = AWAY.contains(&verb);
        // "Trim the silences and the music" does not add any.
        let bare = clause.is_all() && clause.meanings.len() == 1;
        let mut carried = clause;
        carried.meanings.insert(verb.to_string());
        match (self.fit(&carried), alone) {
            // "cut the pauses, captions": take the captions out or put them in?
            (Some(with), Some(alone)) if comma && away && with != alone => None,
            (Some(with), _) => Some((with, Some(verb))),
            (None, _) if away && bare => None,
            (None, alone) => alone.map(|found| (found, None)),
        }
    }

    /// What a clause says, read one way. None when it cannot be read so, or no other way than the
    /// usual one.
    fn read(&self, words: &[Lexeme], way: Way) -> Option<Clause> {
        let mut clause = Clause::default();
        let sticker = match way {
            Way::Sticker => Some(bare_sticker(words).or_else(|| self.sticker_there(words))?),
            _ => named_sticker(words),
        };
        let words = match &sticker {
            Some((name, rest)) => {
                clause.slots.push(Slot::Sticker(name));
                if way == Way::Sticker {
                    clause.meanings.insert("STICKER".into());
                }
                rest
            }
            None => words,
        };
        let voice = asks::named_voice(words);
        let words = match &voice {
            Some((name, rest)) => {
                clause.slots.push(Slot::Voice(name.clone()));
                rest
            }
            None => words,
        };
        let there = self.text_that_is_there(words);
        let words = match &there {
            Some((text, rest)) => {
                clause.slots.push(Slot::Quote(text.clone()));
                rest
            }
            None => words,
        };
        if rewrites(words) {
            clause.meanings.insert("REWRITE".into());
        }
        match self.lead_in(words, way == Way::AllText, &mut clause)? {
            Some(found) => self.collect(&found, &mut clause)?,
            None if way == Way::AllText => return None,
            None => self.collect(words, &mut clause)?,
        }
        if moves(words, &clause) {
            clause.meanings.remove("ADD");
            clause.meanings.insert("MOVE".into());
        }
        // "Cut to the other camera" takes nothing out.
        const CAMERAS: [&str; 6] = ["OTHERCAM", "WHOSPEAKS", "CAM1", "CAM2", "CAM3", "CAM4"];
        let to = |pair: &[Lexeme]| pair[0].word == "cut" && ["to", "sa"].contains(&&*pair[1].word);
        if words.windows(2).any(to) && CAMERAS.iter().any(|m| clause.meanings.contains(*m)) {
            clause.meanings.remove("REMOVE");
            clause.meanings.insert("MAKE".into());
        }
        // "Add follow for more volcano facts" is what an end card says.
        let calls = |slot: &Slot| matches!(slot, Slot::Written(text) if is_call(&lex(&text.to_lowercase())));
        let plain = |m: &String| ["ADD", "ATEND"].contains(&m.as_str());
        if clause.meanings.iter().all(plain)
            && matches!(clause.slots.as_slice(), [only] if calls(only))
        {
            clause.meanings.insert("ENDCARD".into());
        }
        Some(clause)
    }

    /// "Make the rocket bigger", "alisin yung apoy": a sticker that is on the video, by its name
    /// alone. Its name, and the other words of the clause.
    fn sticker_there(&self, words: &[Lexeme]) -> Option<(&'static str, Vec<Lexeme>)> {
        const THE: [&str; 7] = ["the", "my", "that", "yung", "ang", "ung", "'yung"];
        let project = self.scene.project;
        let there = super::added::named(project, "sticker").into_iter();
        let there: Vec<&str> = there
            .filter_map(|item| stickers::name(project, item))
            .collect();
        let named = |i: usize, n: usize| {
            let own = words.get(i..i + n)?;
            let plain = own
                .iter()
                .all(|w| !w.quoted && !FILLING.contains(&w.word.as_str()));
            if !plain || !matches!(known(own).0, Known::Nothing | Known::Meaning("CIRCLE")) {
                return None;
            }
            let text: Vec<&str> = own.iter().map(|w| w.word.as_str()).collect();
            let name = stickers::find(&text.join(" "))?.name;
            let rest = [&words[..i], &words[i + n..]].concat();
            there.contains(&name).then_some((name, rest))
        };
        let begins = (1..words.len()).filter(|&i| THE.contains(&words[i - 1].word.as_str()));
        begins
            .flat_map(|i| [(i, 2), (i, 1)])
            .find_map(|(i, n)| named(i, n))
    }

    /// The words of a text that is on the video, named to say which one: "move the title Day 1 up",
    /// "make the “Day 1” text bigger". And the other words. Not what a new one is to say.
    fn text_that_is_there(&self, words: &[Lexeme]) -> Option<(String, Vec<Lexeme>)> {
        const ABOUT: [&str; 7] = [
            "REMOVE",
            "HIDE",
            "MOVE",
            "BIG",
            "SMALL",
            "HIGHER",
            "LOWERPLACE",
        ];
        let noun = ["TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD"];
        if words.iter().any(|w| w.quoted)
            || !any_meaning(words, &noun)
            || !any_meaning(words, &[&ABOUT[..], &["ADD", "LOWER"]].concat())
        {
            return None;
        }
        let texts = super::text::written(self.scene.project);
        let named = texts.filter_map(|(_, text)| {
            let said: Vec<String> = lex(&text.text.replace('*', ""))
                .into_iter()
                .filter(|l| l.word != "," && l.word != ":")
                .map(|l| l.word)
                .collect();
            let long = said.len();
            let runs = |at: &usize| words[*at..at + long].iter().map(|w| &w.word).eq(&said);
            let at = (0..(words.len() + 1).saturating_sub(long)).find(runs)?;
            // "Remove the text" is about any text, and not about one that says so.
            let rest = [&words[..at], &words[at + long..]].concat();
            let fits = long > 0 && any_meaning(&rest, &noun) && any_meaning(&rest, &ABOUT)
                // "Put the title Day 1 at the bottom", and not "add the title Day 1".
                || long > 0 && any_meaning(&rest, &noun) && self.area_in(&rest);
            fits.then(|| (long, (text.text.clone(), rest)))
        });
        named.max_by_key(|(long, _)| *long).map(|(_, found)| found)
    }

    /// Whether `words` name a place on the picture behind "the title".
    fn area_in(&self, words: &[Lexeme]) -> bool {
        let area = |i: usize| matches!(self.value(&words[i..]), Some((Slot::Area(_), _)));
        words.windows(2).any(the_text) && (0..words.len()).any(area)
    }

    /// Text that follows words such as "where I say" or "that says" is taken as typed, up to a
    /// time or a place at its end, or to its last word when it is `all` text. Returns the words
    /// around it.
    fn lead_in(
        &self,
        words: &[Lexeme],
        all: bool,
        clause: &mut Clause,
    ) -> Option<Option<Vec<Lexeme>>> {
        let lower: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
        let spoken_by_me: Vec<&str> = lower.iter().map(|word| as_speaker(word)).collect();
        // "As I say them", "the line I said twice" and "what I'm saying" quote nothing. "Where I say
        // I was wrong" and "that says It is time" do.
        let nothing = |lead: &[&str], next: usize, spoken: bool| match lower[next] {
            "them" => true,
            "it" => spoken || words[next].raw.starts_with(char::is_lowercase),
            _ if first_person(lower[next]) == "i" => {
                let says = [
                    "say", "said", "says", "saying", "mention", "reads", "reading",
                ];
                !says.contains(lead.last().expect("no lead is empty"))
            }
            _ => false,
        };
        let mut best: Option<(usize, usize, bool)> = None;
        for (leads, spoken) in [(SPOKEN, true), (WRITTEN, false)] {
            for lead in leads {
                let lead: Vec<&str> = lead.split(' ').collect();
                let words_said = if spoken { &spoken_by_me } else { &lower };
                if let Some(at) = words_said.windows(lead.len()).position(|w| w == lead.as_slice())
                    && at + lead.len() < words.len()
                    && (lead[0] != ":" || takes_text(&words[..at]))
                    // "She says some things twice" is about the takes.
                    && (spoken || known(&words[at..]).1 <= lead.len())
                    && !nothing(&lead, at + lead.len(), spoken)
                    && !(lead == ["saying"] && at > 0 && ["i'm", "im"].contains(&lower[at - 1]))
                    && best.is_none_or(|(b, n, _)| at < b || at == b && lead.len() > n)
                {
                    best = Some((at, lead.len(), spoken));
                }
            }
        }
        // "Add a title How to say no" has a lead inside the title.
        let typed = typed(words).filter(|typed| best.is_none_or(|best| typed.0 < best.0));
        let Some((at, len, spoken)) = typed.or(best) else {
            return Some(None);
        };
        if spoken && points(&words[..at], &["to", "from", "at", "sa"]) {
            clause.meanings.insert("TO".into());
        }
        // "Every time I say …"
        let every = ["every", "everytime", "whenever", "tuwing"];
        if spoken && every.contains(&lower[at]) {
            clause.meanings.insert("ALL".into());
        }
        let rest = &words[at + len..];
        // "10 tips in 60 seconds" goes on to the last word. "Day 1 in the corner" names a place,
        // and one that is refused is better than one on the picture.
        let placed = |k: usize| {
            let slot = self.value(&rest[k..]).or_else(|| self.time(&rest[k..]));
            let place =
                |s: &(Slot, usize)| matches!(s.0, Slot::Area(_) | Slot::At(_) | Slot::Range(..));
            slot.as_ref().is_some_and(place) && self.places(rest, k)
        };
        if all && (1..rest.len()).any(placed) {
            return None;
        }
        // "SALE in red" says how it looks. "Lady in Red" is a title, as anything in quotes is.
        let colored = |k: usize| {
            let letters = ["letters", "text", "words", "font", "color", "colour"];
            let after = |used: usize| {
                let mut after = rest[k + used..].iter();
                after.all(|w| letters.contains(&w.word.as_str()))
            };
            ["in", "big", "bold"].contains(&rest[k - 1].word.as_str())
                && rest[k].raw.starts_with(char::is_lowercase)
                && matches!(self.value(&rest[k..]), Some((Slot::Color(_), used)) if after(used))
        };
        let corner =
            |k: usize| matches!(meaning(&rest[k..]), (Some(m), used) if used > 1 && m == "CORNER");
        let odd = |k: usize| colored(k) || corner(k);
        if !spoken && !rest[0].quoted && (1..rest.len()).any(odd) {
            return None;
        }
        let (text, tail) = if rest[0].quoted {
            (rest[0].raw.clone(), 1)
        } else {
            // "When she says every 30 minutes": what she says ends in what looks like a time.
            let small = |w: &Lexeme| !w.quoted && FILLING.contains(&w.word.as_str());
            let said = |k: &usize| {
                spoken
                    && self.says(&as_typed(words, at + len..at + len + k))
                    && (rest[*k..].iter().all(small) || self.places(rest, *k))
            };
            // "When she says dramatic, zoom in": what is said ends where the request begins.
            let opens = spoken && words[..at].iter().all(small);
            let deed = |w: &[Lexeme]| match known(w).0 {
                Known::Meaning(m) => DEEDS.contains(&m) || ADDED.contains(&m),
                _ => w[0].word == ",",
            };
            let first = |k: &usize| {
                opens && deed(&rest[*k..]) && self.says(&as_typed(words, at + len..at + len + k))
            };
            // "What happens at the end?" is a question to the last word.
            let last = rest.iter().rev().find(|w| w.word != ",");
            let question = ASKED.contains(&rest[0].word.as_str())
                && last.is_some_and(|w| w.signs.contains('?'))
                && !words[..at]
                    .iter()
                    .any(|w| POLITE.contains(&w.word.as_str()));
            let end = (1..=rest.len()).rev().find(said);
            let end = end.or_else(|| (1..rest.len()).rev().find(first));
            let end = end.unwrap_or_else(|| {
                let end = (1..rest.len()).find(|&k| !all && self.places(rest, k));
                end.filter(|_| !question).unwrap_or(rest.len())
            });
            // "At the top" ends with the place, and its small words are no part of the text either.
            let small = [
                "at", "in", "on", "the", "from", "sa", "ng", "and", "for", "during",
            ];
            let mut last = end;
            while end < rest.len() && last > 1 && small.contains(&rest[last - 1].word.as_str()) {
                last -= 1;
            }
            let range = at + len..at + len + last;
            let text = if spoken {
                as_typed(words, range)
            } else {
                on_screen(words, range)
            };
            (text, end)
        };
        if all && rest[0].quoted {
            return None;
        }
        // 'Say "Welcome"' is read out loud. Without the quotes it may be a wish: "say it better".
        if !spoken
            && rest[0].quoted
            && lower[at..at + len] == ["say"]
            && lower[..at].iter().all(|word| FILLING.contains(word))
        {
            clause.meanings.insert("READ".into());
        }
        if text.is_empty() || !rest[0].quoted && !spoken && goes_on(rest) {
            return None;
        }
        if spoken {
            // The ums are what VeeCut hears of them, and it says so when there are none.
            let hum = matches!(
                meaning(&lex(&text)),
                (Some(m), used) if m == "FILLER" && used == text.split(' ').count()
            ) || text.eq_ignore_ascii_case("ano");
            if hum && !rest[0].quoted {
                clause.meanings.insert("ALL".into());
            }
            // Only what is really said in the video counts, unless it was quoted.
            if !rest[0].quoted && !hum && !self.says(&text) {
                // "Make the words pop" is no quote either.
                if lower[at + len - 1].starts_with("word") {
                    return Some(None);
                }
                let end = (1..rest.len()).find(|&k| {
                    rest[k].word == ","
                        || matches!(known(&rest[k..]).0, Known::Meaning(m) if DEEDS.contains(&m))
                });
                let end = at + len + end.unwrap_or(rest.len());
                self.unsaid
                    .borrow_mut()
                    .get_or_insert(as_typed(words, at + len..end));
                return None;
            }
            clause.slots.push(Slot::Spoken(text));
        } else {
            // "Put their names, Ana Reyes and Ben Cruz" wants a tag for each of them.
            let several = |w: &Lexeme| ["names", "tags", "nametags"].contains(&w.word.as_str());
            let joined = [" and ", " & ", " at "]
                .iter()
                .any(|and| text.contains(and));
            if joined && words[..at].iter().any(several) {
                return None;
            }
            clause.slots.push(Slot::Written(text));
        }
        Some(Some(
            words[..at].iter().chain(&rest[tail..]).cloned().collect(),
        ))
    }

    /// Whether the text `words` ends before `k`, because only times, places and sizes follow.
    fn places(&self, words: &[Lexeme], k: usize) -> bool {
        const ENDS: [&str; 5] = ["ALL", "ONLYFIRST", "ONLYLAST", "ATEND", "ATSTART"];
        let rest = &words[k..];
        // "5 tips in 5 minutes at 0:03"
        if length(rest).is_some() {
            return false;
        }
        // "Premiere at 8:00"
        let end = super::length(self.scene.project);
        if matches!(self.time(rest), Some((Slot::At(t), _)) if t >= end) {
            return false;
        }
        let placed = matches!(known(rest).0, Known::Meaning("ATSTART" | "ATEND"));
        let value = self.value(rest).map(|(slot, _)| slot);
        // "My way to the top" goes nowhere on the picture. "Danger at the top" does.
        if let Some(Slot::Area(_)) = value {
            let small = |w: &&Lexeme| ["the", "my"].contains(&w.word.as_str());
            let before = words[..k].iter().rev().find(|w| !small(w));
            if !before.is_some_and(|w| ["at", "in", "on", "sa"].contains(&w.word.as_str())) {
                return false;
            }
        }
        let mut tail = Clause::default();
        (!FILLING.contains(&rest[0].word.as_str())
            || placed
            || value.is_some()
            || self.time(rest).is_some())
            && self.collect(rest, &mut tail).is_some()
            && (placed || !tail.is_all())
            && tail.meanings.iter().all(|m| ENDS.contains(&m.as_str()))
            // "5 tips in 5 minutes" and "my first line" are a title to the end.
            && !tail.slots.iter().any(|s| {
                matches!(
                    s,
                    Slot::Color(_)
                        | Slot::Quote(_)
                        | Slot::File(..)
                        | Slot::Length(..)
                        | Slot::Times(_)
                        | Slot::Part(_)
                        | Slot::By(_)
                        | Slot::Line(_)
                )
            })
    }

    pub fn has_shape(&self, slot: &Slot) -> bool {
        let canvas = &self.scene.project.canvas;
        matches!(slot, Slot::Shape(shape) if Canvas::from_aspect(shape)
            .is_some_and(|c| (c.width, c.height) == (canvas.width, canvas.height)))
    }

    pub fn said(&self) -> Option<&Said> {
        self.said.get_or_init(|| self.scene.said()).as_ref()
    }

    pub(super) fn says(&self, phrase: &str) -> bool {
        self.said()
            .is_some_and(|said| !said.find(phrase).is_empty())
    }

    /// Reads every word into meanings and values. `None` when the clause says something the
    /// actions have no word for.
    fn collect(&self, words: &[Lexeme], clause: &mut Clause) -> Option<()> {
        // Whether the last thing read is one that goes: "cut the music".
        let mut goes = false;
        let mut i = 0;
        while i < words.len() {
            let here = &words[i..];
            if here[0].quoted {
                // "Start the video at “…”"
                let edge = ["START", "END"]
                    .iter()
                    .any(|m| clause.meanings.contains(*m));
                let at = ["at", "from", "sa", "when", "with"];
                let at = i > 0 && at.contains(&words[i - 1].word.as_str());
                if edge && at || points(&words[..i], &["to", "from", "at", "sa"]) {
                    clause.meanings.insert("TO".into());
                }
                // The ums in 'remove the "um"' are not one phrase to find.
                let filler = matches!(
                    meaning(&lex(&here[0].raw)),
                    (Some(m), used) if m == "FILLER" && used == here[0].raw.split(' ').count()
                );
                if filler {
                    clause.meanings.insert("FILLER".into());
                } else {
                    clause.slots.push(Slot::Quote(here[0].raw.clone()));
                }
                i += 1;
                continue;
            }
            if let Some((_, shape)) = SHAPES.iter().find(|(name, _)| *name == here[0].word) {
                clause.slots.push(Slot::Shape(shape));
                i += 1;
                continue;
            }
            // "Add veecut.app at the end"
            if is_address(&here[0].word) {
                clause.slots.push(Slot::Written(here[0].raw.clone()));
                if !any_meaning(words, &HOLDS_TEXT) {
                    clause.meanings.insert("TITLE".into());
                }
                i += 1;
                continue;
            }
            // The nineties, not ninety seconds.
            let decade = here[0].word == "90s" && meaning(here).1 > 1;
            let time = (!decade).then(|| self.time(here)).flatten();
            if let Some((slot, used)) = time.or_else(|| self.value(here)) {
                // "Cut it to the first 30 seconds" keeps them.
                if matches!(slot, Slot::Range(..)) && points(&words[..i], &["to"]) {
                    clause.meanings.insert("TO".into());
                }
                // "Cut until 0:20" leaves open which side goes. "Delete until 0:20" does not.
                let small = |w: &&Lexeme| !FILLING.contains(&w.word.as_str());
                let verb = words[..i].iter().rev().find(small).map(|w| w.word.as_str());
                let cuts = ["cut", "trim", "crop", "putulin", "gupitin"];
                let until = ["until", "till", "hanggang"].contains(&here[0].word.as_str());
                if until && verb.is_some_and(|w| cuts.contains(&w)) {
                    clause.meanings.insert("EITHER".into());
                }
                // "Putulin mo sa 45 seconds" says how long it gets, and "sa 0:45" where.
                let slot = match slot {
                    Slot::At(t)
                        if here[0].word == "sa"
                            && !here[1].word.contains(':')
                            && verb.is_some_and(|w| cuts.contains(&w)) =>
                    {
                        Slot::Length(t, true)
                    }
                    slot => slot,
                };
                // "Cut 3 seconds and 0:20" is no part that begins at 0:20.
                let bare = here[0].word.starts_with(|c: char| c.is_ascii_digit());
                let joined = i > 0 && ["and", ",", "&"].contains(&words[i - 1].word.as_str());
                let long = |s: &Slot| matches!(s, Slot::Length(..) | Slot::For(_));
                if matches!(slot, Slot::At(_)) && bare && joined && clause.slots.iter().any(long) {
                    return None;
                }
                // "Green (#00FF00)" says it twice, the second time exactly.
                if here[0].word.starts_with('#')
                    && matches!(clause.slots.last(), Some(Slot::Color(_)))
                {
                    clause.slots.pop();
                }
                clause.slots.push(slot);
                i += used;
                continue;
            }
            let (meaning, used) = meaning(here);
            let word = here[0].word.as_str();
            if used == 1 && REFUSED.contains(&word) {
                return None;
            }
            let part = ["part", "parts", "parte", "section", "portion"];
            if meaning.is_none() && used == 1 && part.contains(&word) {
                clause.slots.push(Slot::Piece);
            }
            // "Move the captions up"
            if word == "up" && used == 1 && clause.meanings.contains("MOVE") {
                clause.meanings.insert("HIGHER".into());
            }
            // "Turn off the captions", "turn the music off", "captions off"
            let turned = |w: &Lexeme| ["turn", "switch", "shut"].contains(&w.word.as_str());
            let last = here[1..].iter().all(|w| FILLING.contains(&w.word.as_str()));
            if word == "off" && used == 1 && (i == 0 || last || turned(&words[i - 1])) {
                clause.meanings.remove("MAKE");
                clause.meanings.insert("REMOVE".into());
                i += 1;
                continue;
            }
            // "Turn off the sounds" and "no sound effects" are not all of the sound.
            let effects = ["effects", "effect", "fx"];
            let effects = here
                .get(used)
                .is_some_and(|w| effects.contains(&w.word.as_str()));
            let sounds = effects || here[..used].iter().any(|w| w.word == "sounds");
            if sounds && meaning.as_deref() == Some("MUTESOUND") {
                let off = ["turn", "patayin"].contains(&word);
                let verb = if off { "MUTE" } else { "REMOVE" };
                clause.meanings.extend([verb, "SOUND"].map(String::from));
                i += used + usize::from(effects);
                continue;
            }
            // "Over 20 seconds" is no length to cut to, and "cut the music to the video" makes it
            // shorter.
            if used == 1 && (word == "over" && length(&here[1..]).is_some() || word == "to" && goes)
            {
                return None;
            }
            if let Some(meaning) = meaning {
                // "Too fast" and "so grainy" want less of it. What has an action is a form of its
                // own, as "too dark".
                let much = match i.checked_sub(1).map_or("", |at| words[at].word.as_str()) {
                    "too" | "masyado" => true,
                    "so" => QUALITIES.contains(&meaning.as_str()),
                    _ => false,
                };
                if much && !FAULTS.contains(&word) {
                    return None;
                }
                // "Trim the video to the song": the song is not what goes.
                let added = ADDED.contains(&meaning.as_str());
                let thing =
                    added || ["PAUSE", "LONGPAUSE", "RETAKE", "FILLER"].contains(&meaning.as_str());
                if thing && points(&words[..i], &["to", "with", "on", "sa"]) {
                    clause.meanings.insert("TO".into());
                }
                goes = added && AWAY.iter().any(|verb| clause.meanings.contains(*verb));
                clause.meanings.insert(meaning);
            }
            // "Trim this down" with a clip picked
            let this = used > 1 && here[..used].iter().any(|w| w.word == "this");
            if this && !self.scene.selection.is_empty() {
                clause.slots.push(Slot::This(false));
            }
            i += used;
        }
        Some(())
    }

    /// Every value in `words`, whatever the words between them say.
    pub(super) fn slots(&self, words: &[Lexeme]) -> Vec<Slot> {
        let mut slots = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let here = &words[i..];
            let found = (!here[0].quoted).then(|| self.time(here).or_else(|| self.value(here)));
            match found.flatten() {
                Some((slot, used)) => {
                    slots.push(slot);
                    i += used;
                }
                None => i += 1,
            }
        }
        slots
    }

    /// What `text` says of a moment without saying what goes: "cut at 0:20", "trim it until 0:20",
    /// "stop the video at 0:20". True for the last, which may also hold the picture there. "Delete
    /// at 0:20" leaves out what.
    pub(super) fn open_cut(&self, text: &str) -> Option<(Slot, bool)> {
        const CUTS: [&str; 7] = ["cut", "trim", "crop", "putulin", "gupitin", "stop", "end"];
        let words = corrected(lex(text), |_| false);
        if !words.iter().any(|w| CUTS.contains(&w.word.as_str())) {
            return None;
        }
        let mut clause = Clause::default();
        self.collect(&words, &mut clause)?;
        let stops = clause.meanings.remove("STOPVIDEO");
        clause.meanings.remove("EITHER");
        let cuts = clause.meanings.len() == 1 && AWAY.iter().any(|m| clause.meanings.contains(*m));
        match clause.slots.as_slice() {
            [slot @ (Slot::At(_) | Slot::Until(_))] if cuts || stops => Some((slot.clone(), stops)),
            _ => None,
        }
    }

    fn value(&self, words: &[Lexeme]) -> Option<(Slot, usize)> {
        let phrase = |n: usize| {
            words
                .get(..n)
                .filter(|w| w.iter().all(|l| !l.quoted))
                .map(|w| {
                    w.iter()
                        .map(|l| l.word.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
        };
        for n in (1..=5).rev() {
            let Some(text) = phrase(n) else { continue };
            let text = text.strip_prefix("inbox/").unwrap_or(&text).to_string();
            // "black bars" and "clean" mean more than a colour or a corner.
            let known = n < 5
                && (n + 1..=5).any(|m| {
                    phrase(m).is_some_and(|longer| {
                        let longer: Vec<&str> = longer.split(' ').collect();
                        DICTIONARY.forms.contains_key(&form(&longer))
                    })
                });
            if known {
                continue;
            }
            if let Some((_, shape)) = SHAPES.iter().find(|(name, _)| *name == text) {
                return Some((Slot::Shape(shape), n));
            }
            if let Some((_, half)) = HALVES.iter().find(|(name, _)| *name == text) {
                return Some((Slot::Half(half), n));
            }
            if let Some((_, area)) = AREAS.iter().find(|(name, _)| *name == text) {
                return Some((Slot::Area(area), n));
            }
            if let Some((_, color)) = COLORS.iter().find(|(name, _)| *name == text) {
                return Some((Slot::Color(*color), n));
            }
            if let Some((id, _)) = self
                .styles()
                .iter()
                .find(|(id, short)| *short == text || *id == text)
            {
                return Some((Slot::Style(id.clone()), n));
            }
            if let Some((_, file, kind)) = self.files().iter().find(|(name, ..)| *name == text) {
                return Some((Slot::File(file.clone(), *kind), n));
            }
        }
        let word = words[0].word.as_str();
        if let Some(hex) = word.strip_prefix('#').filter(|h| h.len() == 6) {
            return Color::parse(hex).ok().map(|c| (Slot::Color(c), 1));
        }
        if ["here", "dito", "rito"].contains(&word)
            || word == "right" && phrase(2).as_deref() == Some("right here")
        {
            return Some((Slot::Here, if word == "right" { 2 } else { 1 }));
        }
        let next = |i: usize| words.get(i).map_or("", |w| w.word.as_str());
        let clip = |i: usize| ["clip", "part", "shot", "scene", "bit"].contains(&next(i));
        // "The second clip", "clip 2", and "the second photo" where the video is made of photos
        let photo = |word: &str| {
            let photos = ["photo", "picture", "pic", "image", "litrato", "larawan"];
            let project = self.scene.project;
            let mut main = project.main().items.iter().filter_map(Item::clip);
            photos.contains(&word)
                && main.next().is_some_and(|clip| {
                    let asset = project.asset(&clip.asset);
                    asset.is_some_and(|asset| asset.kind == AssetKind::Image)
                })
        };
        let whole =
            |i: usize| ["clip", "shot", "scene", "eksena"].contains(&next(i)) || photo(next(i));
        if whole(1)
            && let Some((_, nth)) = NTH.iter().find(|(name, _)| *name == word)
        {
            return Some((Slot::Nth(*nth), 2));
        }
        if whole(0)
            && let Ok(nth @ 1..) = next(1).trim_start_matches('#').parse()
        {
            return Some((Slot::Nth(nth), 2));
        }
        if ["selected", "napiling"].contains(&word) && whole(1) {
            return Some((Slot::This(true), 2));
        }
        if clip(0) && next(1) == "na" && ["to", "'to", "ito"].contains(&next(2)) {
            return Some((Slot::This(true), 3));
        }
        let this = ["this", "ito", "itong", "etong", "tong", "'tong", "'to"].contains(&word)
            || word == "to" && words.len() == 1;
        if this {
            let thing = words.get(1).map(|_| known(&words[1..]).0);
            // "This caption" is one of many. "This video" is all of it, and "this song" a file.
            let one = clip(1)
                || matches!(
                    thing,
                    Some(Known::Meaning(
                        "CAPTION"
                            | "PAUSE"
                            | "LONGPAUSE"
                            | "RETAKE"
                            | "FILLER"
                            | "TRANSITION"
                            | "EFFECT"
                            | "FILTER",
                    ))
                );
            let whole = ["video", "vid", "edit", "reel", "vlog", "podcast"].contains(&next(1))
                || thing == Some(Known::Meaning("MUSIC"));
            if one || !whole && !self.scene.selection.is_empty() {
                return Some((Slot::This(clip(1)), 1 + usize::from(clip(1))));
            }
        }
        None
    }

    fn time(&self, words: &[Lexeme]) -> Option<(Slot, usize)> {
        let word = |i: usize| {
            words
                .get(i)
                .filter(|w| !w.quoted)
                .map_or("", |w| w.word.as_str())
        };
        let end = super::length(self.scene.project);
        // "first 3 seconds", "last 5 seconds"
        let skip = usize::from(["the", "yung", "ang"].contains(&word(0)));
        // "the second line", "yung huling linya"
        if ["line", "linya", "sentence", "pangungusap"].contains(&word(skip + 1))
            && let Some((_, nth)) = NTH.iter().find(|(name, _)| *name == word(skip))
        {
            return Some((Slot::Line(*nth), skip + 2));
        }
        if let Some(part) = self.part_from(words) {
            return Some(part);
        }
        if ["first", "last", "unang", "huling"].contains(&word(skip))
            && let Some((d, n)) = length(&words[skip + 1..])
        {
            let last = ["last", "huling"].contains(&word(skip));
            let range = if last {
                Slot::Range((end - d).max(0.0), end)
            } else {
                Slot::Range(0.0, d.min(end))
            };
            return Some((range, skip + 1 + n));
        }
        // "the second half"
        if ["half", "kalahati"].contains(&word(skip + 1)) {
            let middle = self.edge(end / 2.0, parts::NEAR);
            let half = match word(skip) {
                "first" | "unang" => Some(Slot::Range(0.0, middle)),
                "second" | "last" | "pangalawang" | "ikalawang" | "huling" => {
                    Some(Slot::Range(middle, end))
                }
                _ => None,
            };
            if let Some(half) = half {
                return Some((half, skip + 2));
            }
        }
        // "everything after 0:20", "before the 5 second mark"
        let past = ["after", "past", "pagkatapos"].contains(&word(0));
        if past || ["before", "until", "till", "hanggang", "bago"].contains(&word(0)) {
            let skip = 1 + usize::from(["the", "ng", "ang", "sa", "mag"].contains(&word(1)));
            // "Everything before “…”" goes by when that is said.
            let quote = words.get(1).filter(|w| w.quoted);
            if let Some((from, to)) = quote.and_then(|w| self.when_said(&w.raw)) {
                let slot = if past {
                    Slot::Past(to)
                } else {
                    Slot::Until(from)
                };
                return Some((slot, 2));
            }
            if let Some((t, true, n)) = moment(words.get(skip..).unwrap_or_default(), false) {
                let mark = usize::from(word(skip + n) == "mark");
                let slot = if past { Slot::Past(t) } else { Slot::Until(t) };
                return Some((slot, skip + n + mark));
            }
        }
        // "from the start until 0:05", "mula simula hanggang 0:05"
        let skip = 1 + usize::from(["the", "sa"].contains(&word(1)));
        if ["from", "mula"].contains(&word(0))
            && ["start", "beginning", "simula", "umpisa"].contains(&word(skip))
            && ["to", "until", "till", "hanggang"].contains(&word(skip + 1))
            && let Some((b, _, n)) = moment(words.get(skip + 2..).unwrap_or_default(), true)
            && b > 0.0
        {
            return Some((Slot::Range(0.0, b), skip + 2 + n));
        }
        // "from 0:05 to 0:10", "between 5 and 10 seconds", "0:05-0:10"
        let between = match (word(0), word(1), word(2)) {
            ("sa", "pagitan", "ng") => 3,
            ("in", "between", _) | ("pagitan", "ng", _) => 2,
            ("between" | "mula" | "sa", ..) => 1,
            _ => 0,
        };
        let lead = between.max(usize::from(word(0) == "from"));
        // "seconds 10 to 16"
        let named = usize::from(["second", "seconds"].contains(&word(lead)));
        let lead = lead + named;
        // A bare "5" starts a range when its end is clearly a time: "5 to 10 seconds".
        let ranged = lead > 0
            || ["to", "-", "hanggang"].contains(&word(1))
                && moment(words.get(2..).unwrap_or_default(), false).is_some();
        if let Some((a, _, n)) = moment(&words[lead..], ranged) {
            let mid = lead + n;
            // "2 seconds at 0:20" and "0:05 and 0:10" are no stretch, "between 0:05 and 0:10" is.
            let joined = between > 0 && ["and", "at"].contains(&word(mid));
            if (joined || ["to", "until", "-", "till", "hanggang"].contains(&word(mid)))
                && let Some((b, _, m)) = moment(&words[mid + 1..], true)
                && b > a
            {
                return Some((Slot::Range(a, b), mid + 1 + m));
            }
            // "from 20s to the end", "mula 0:20 hanggang dulo"
            let skip = mid + 1 + usize::from(["the", "sa"].contains(&word(mid + 1)));
            if ["to", "until", "till", "hanggang"].contains(&word(mid))
                && ["end", "dulo"].contains(&word(skip))
                && a < end
            {
                return Some((Slot::Range(a, end), skip + 1));
            }
        }
        match word(0) {
            "at" | "sa" | "starting" | "from" | "around" | "@" => {
                let skip = 1 + usize::from(["at", "from", "the"].contains(&word(1)));
                if let Some((t, clear, n)) = moment(&words[skip..], true) {
                    // "at 2x" is a speed, "at 5" is not a time by itself.
                    let mark = usize::from(["mark"].contains(&word(skip + n)));
                    if clear || mark == 1 {
                        return Some((Slot::At(t), skip + n + mark));
                    }
                }
                if let Some((x, n)) = times(&words[1..]) {
                    return Some((Slot::Times(x), 1 + n));
                }
            }
            "for" | "ng" | "nang" => {
                let skip = 1 + usize::from(["about", "around", "like", "mga"].contains(&word(1)));
                if let Some((d, n)) = length(words.get(skip..).unwrap_or_default()) {
                    return Some((Slot::For(d), skip + n));
                }
                if word(0) != "for"
                    && let Some((p, n)) = part(&words[1..])
                {
                    return Some((Slot::Part(p), 1 + n));
                }
            }
            "to" | "into" | "in" | "under" | "within" | "around about" | "about" | "max"
            | "only" => {
                let skip = 1 + usize::from(
                    ["under", "about", "around", "just", "only"].contains(&word(1)),
                );
                if let Some((d, n)) = length(&words[skip..]) {
                    return Some((Slot::Length(d, true), skip + n + long(word(skip + n))));
                }
                if let Some((x, n)) = times(&words[1..]).or_else(|| share(&words[1..])) {
                    return Some((Slot::Times(x), 1 + n));
                }
            }
            "by" => {
                if let Some((d, n)) = length(&words[1..]) {
                    return Some((Slot::By(d), 1 + n));
                }
                if let Some((p, n)) = part(&words[1..]) {
                    return Some((Slot::Part(p), 1 + n));
                }
                if let Some((x, n)) = times(&words[1..]) {
                    return Some((Slot::Times(x), 1 + n));
                }
            }
            _ => {}
        }
        if let Some((d, n)) = length(words) {
            if ["shorter", "less", "off"].contains(&word(n)) {
                return Some((Slot::By(d), n + 1));
            }
            return Some((Slot::Length(d, false), n + long(word(n))));
        }
        // "20% slower"
        if word(0) != "half"
            && let Some((p, n)) = part(words)
        {
            return Some((Slot::Part(p), n));
        }
        if let Some((x, n)) = times(words) {
            return Some((Slot::Times(x), n));
        }
        if word(0).contains(':')
            && let Some((t, true, n)) = moment(words, false)
        {
            return Some((Slot::At(t), n));
        }
        None
    }

    /// "2 seconds at 0:20", "3 seconds before 0:10", "2 seconds dito": a length and where it is.
    fn part_from(&self, words: &[Lexeme]) -> Option<(Slot, usize)> {
        let (d, n) = length(words)?;
        let word = |i: usize| {
            let word = words.get(i).filter(|w| !w.quoted);
            word.map_or("", |w| w.word.as_str())
        };
        let to = |t: f64, used: usize| Some((Slot::Range(t, t + d), used));
        match word(n) {
            "here" | "dito" | "rito" => return to(self.scene.at, n + 1),
            "at" | "sa" | "from" | "after" | "starting" | "before" | "mula" | "simula"
            | "pagkatapos" | "bago" => {}
            _ => return None,
        }
        let small = ["at", "from", "the", "ng", "sa", "mag"];
        let from = n + 1 + usize::from(small.contains(&word(n + 1)));
        // "3 seconds before the end"
        if ["before", "bago"].contains(&word(n)) && ["end", "dulo", "ending"].contains(&word(from))
        {
            let end = super::length(self.scene.project);
            return Some((Slot::Range((end - d).max(0.0), end), from + 1));
        }
        let (t, clear, used) = moment(words.get(from..)?, false)?;
        let used = from + used + usize::from(word(from + used) == "mark");
        match word(n) {
            _ if !clear => None,
            "before" | "bago" => Some((Slot::Range((t - d).max(0.0), t), used)),
            _ => to(t, used),
        }
    }

    /// The wrong word of "change moon to Mars" when no caption and no title has it, and none of the
    /// words says anything else here.
    pub(super) fn nowhere(&self, words: &[Lexeme]) -> Option<String> {
        const CHANGES: [&str; 6] = ["change", "replace", "fix", "correct", "palitan", "itama"];
        let words = without_the_caption(words);
        if !CHANGES.contains(&words.first()?.word.as_str()) || words.iter().any(|w| w.quoted) {
            return None;
        }
        let lower: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
        let (wrong, right, _) = correction(&lower, &|_| false)?;
        let own = |w: &Lexeme| known(std::slice::from_ref(w)).0 == Known::Nothing;
        let plain = |words: &[Lexeme]| {
            words.iter().any(own)
                && words.len() <= 4
                && (words.iter()).all(|w| own(w) || FILLING.contains(&w.word.as_str()))
        };
        let fits = plain(&words[wrong.clone()]) && plain(&words[right]);
        let text = as_typed(words, wrong);
        (fits && !shown(self.scene, &text)).then_some(text)
    }

    /// The first two moments of `text` that make a stretch the wrong way round, as "from 0:50 to
    /// 0:10", and the text with them in order.
    pub(super) fn backwards(&self, text: &str) -> Option<(f64, f64, String)> {
        let words = lex(text);
        let clear = |i: usize| moment(words.get(i..)?, false).filter(|(_, clear, _)| *clear);
        (0..words.len()).find_map(|i| {
            let (a, _, n) = clear(i)?;
            let mid = i + n;
            let to = ["to", "until", "till", "hanggang", "-", "and", "at"];
            let to = to.contains(&words.get(mid)?.word.as_str());
            let (b, _, m) = clear(mid + 1).filter(|(b, ..)| to && *b < a)?;
            let parts = [
                0..i,
                mid + 1..mid + 1 + m,
                mid..mid + 1,
                i..mid,
                mid + 1 + m..words.len(),
            ];
            let parts = parts.map(|part| as_typed(&words, part));
            let parts: Vec<&str> = parts
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty())
                .collect();
            Some((a, b, parts.join(" ")))
        })
    }

    /// From when to when `phrase` is said, with the pause on both sides of it left out.
    pub(super) fn when_said(&self, phrase: &str) -> Option<(f64, f64)> {
        let (from, to) = self.said()?.once(phrase, self.scene.at).ok()?;
        Some((self.edge(from - 0.04, 0.15), self.edge(to + 0.04, 0.15)))
    }

    fn styles(&self) -> &[(String, String)] {
        self.styles.get_or_init(|| {
            picture::styles(self.scene.ws)
                .into_iter()
                .map(|(id, short)| (id, short.to_lowercase()))
                .collect()
        })
    }

    /// Lowercase names of the files a request may mean, with and without their extension.
    pub(super) fn files(&self) -> &[(String, String, AssetKind)] {
        self.files.get_or_init(|| {
            let mut found: Vec<(String, String, AssetKind)> = Vec::new();
            let mut add = |path: &std::path::Path, value: String, kind: AssetKind| {
                for part in [path.file_name(), path.file_stem()].into_iter().flatten() {
                    // As typed words: "my-photo.jpg" is lexed like that.
                    let name = part.to_string_lossy().to_lowercase();
                    let mut names = vec![name.clone()];
                    // "The sunday drive song" is sunday-drive.mp3.
                    if !name.contains('.') && name.contains(['-', '_']) {
                        names.push(name.replace(['-', '_'], " "));
                    }
                    for name in names {
                        let words: Vec<String> = lex(&name).into_iter().map(|l| l.word).collect();
                        let name = words.join(" ");
                        if !found.iter().any(|(n, v, _)| *n == name && *v == value) {
                            found.push((name, value.clone(), kind));
                        }
                    }
                }
            };
            let project = self.scene.project;
            for asset in &project.assets {
                add(&asset.path, asset.id.clone(), asset.kind);
            }
            let ws = self.scene.ws;
            for folder in [ws.inbox(), ws.root.join("my-sounds/music"), ws.footage()] {
                for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                    let path = entry.path();
                    let Some(kind) = kind_of(&path) else { continue };
                    let known = project
                        .assets
                        .iter()
                        .any(|a| a.path.file_name() == path.file_name() && a.kind == kind);
                    if !known {
                        add(&path, path.display().to_string(), kind);
                    }
                }
            }
            // A name two files share, or that is an everyday word here, names neither.
            let names: Vec<String> = found.iter().map(|f| f.0.clone()).collect();
            found.retain(|(name, ..)| {
                name.len() >= 3
                    && names.iter().filter(|n| *n == name).count() == 1
                    && !FILLING.contains(&name.as_str())
                    && !DICTIONARY
                        .forms
                        .contains_key(&name.split(' ').map(stem).collect::<Vec<_>>())
            });
            found
        })
    }

    /// The actions a clause asks for, when every part of it has a place.
    fn fit(&self, clause: &Clause) -> Option<Vec<Match>> {
        let mut clause = clause.clone();
        settle(&mut clause.meanings);
        let clause = &clause;
        let meanings: BTreeSet<&str> = clause.meanings.iter().map(String::as_str).collect();
        if let Some(rest) = self.kept(&meanings, &clause.slots) {
            return Some(rest);
        }
        if let Some(moved) = self.placed(clause) {
            return Some(moved);
        }
        let colored = meanings.contains("FIRSTLOOK")
            || clause.slots.iter().any(|s| matches!(s, Slot::Color(_)));
        if colored
            && meanings.contains("TEXT")
            && !meanings.contains("CAPTION")
            && super::captions::shown(self.scene.project)
            && super::text::meant(self.scene.project).next().is_some()
        {
            return None;
        }
        if let Some(both) = self.bigger_in_color(clause) {
            return Some(both);
        }
        // "Add music na mahina lang" is music and then a step quieter. "Put the music lower" is
        // only that when there is music.
        let song = |s: &Slot| matches!(s, Slot::File(_, AssetKind::Audio));
        let song = clause.slots.iter().any(song);
        if meanings.contains("ADD") && (song || meanings.contains("MUSIC")) {
            let mut music = clause.clone();
            let quiet = ["QUIETER", "FAINT", "SOFTLY", "MINIMAL", "LIGHT"];
            let quiet = quiet.map(|m| music.meanings.remove(m));
            if quiet.contains(&true) {
                if !song && super::sound::beds(self.scene.project).next().is_some() {
                    music.meanings.remove("ADD");
                    music.meanings.insert("QUIETER".into());
                    return self.fit(&music);
                }
                let mut found = self.fit(&music)?;
                // Under a voice it is quieter by itself.
                if !meanings.contains("DUCK") {
                    found.push(self.quieter_music());
                }
                return Some(found);
            }
        }
        if meanings.contains("PUNCHY") && !meanings.contains("MUSIC") {
            let rest: BTreeSet<&str> =
                &meanings - &BTreeSet::from(["PUNCHY", "MAKE", "MORE", "BIT"]);
            if rest.is_empty()
                && clause.slots.is_empty()
                && super::cuts::on_camera(self.scene.project)
            {
                return Some(vec![
                    self.matched(
                        "cut_pauses",
                        Inputs::from([("pace".into(), "tight".into())]),
                    ),
                    self.matched("punch_ins", Inputs::new()),
                ]);
            }
            return None;
        }
        let mut found = None;
        for action in all() {
            let Some(inputs) = self.inputs(action, &meanings, &clause.slots) else {
                continue;
            };
            if found.is_some() {
                return None;
            }
            found = Some(vec![self.matched(action.id, inputs)]);
        }
        found
    }

    /// "Make the captions bigger and yellow", where the look with that name would make them
    /// smaller: the color, and then a step bigger.
    fn bigger_in_color(&self, clause: &Clause) -> Option<Vec<Match>> {
        const PLAIN: [&str; 9] = [
            "CAPTION", "LYRIC", "TEXT", "BIG", "MAKE", "USE", "COLOR", "FONT", "MORE",
        ];
        let project = self.scene.project;
        let has = |meaning: &str| clause.meanings.contains(meaning);
        let words = has("CAPTION") || has("LYRIC") || has("TEXT");
        let [Slot::Color(color)] = clause.slots.as_slice() else {
            return None;
        };
        let plain = clause.meanings.iter().all(|m| PLAIN.contains(&m.as_str()));
        if !(has("BIG") && words && plain)
            || !super::captions::shown(project)
            || project.captions.size < super::captions::look("big_yellow").size
        {
            return None;
        }
        let color = Inputs::from([("color".into(), color.to_string())]);
        let size = Inputs::from([("size".into(), "bigger".into())]);
        Some(vec![
            self.matched("caption_style", color),
            self.matched("caption_size", size),
        ])
    }

    /// "Make it 15 seconds for Reels" on a wide video: another shape, and shorter.
    fn shorter_for(&self, words: &[Lexeme]) -> Option<Vec<Match>> {
        if words.iter().any(|w| JOINS.contains(&w.word.as_str())) {
            return None;
        }
        let clause = self.read(words, Way::Usual)?;
        let new = |slot: &&Slot| matches!(slot, Slot::Shape(_)) && !self.has_shape(slot);
        let shape = clause.slots.iter().find(new)?;
        let mut rest = clause.clone();
        rest.slots.retain(|slot| slot != shape);
        let short = self.fit(&rest)?;
        let Slot::Shape(shape) = shape else {
            return None;
        };
        let inputs = Inputs::from([("shape".into(), (*shape).to_string())]);
        let turn = self.matched("change_shape", inputs);
        (short.len() == 1 && short[0].action == "make_shorter")
            .then(|| [vec![turn], short].concat())
    }

    /// "Captions at the top", "big yellow captions at the bottom": the captions somewhere else, after
    /// what else is wanted of them.
    fn placed(&self, clause: &Clause) -> Option<Vec<Match>> {
        const OFF: [&str; 5] = ["REMOVE", "HIDE", "TRIM", "MUTE", "REWRITE"];
        let project = self.scene.project;
        let has = |meaning: &str| clause.meanings.contains(meaning);
        // "The text" is the captions where there is no other.
        let text = has("TEXT")
            && super::captions::shown(project)
            && super::text::meant(project).next().is_none();
        if !(has("CAPTION") || has("LYRIC") || text) || OFF.iter().any(|m| has(m)) {
            return None;
        }
        let mut rest = clause.clone();
        let to = asks::place(&mut |word| rest.meanings.remove(word), &mut rest.slots)?;
        if ["left", "right"].contains(&to) {
            return None;
        }
        let step = Inputs::from([("what".into(), "captions".into()), ("to".into(), to.into())]);
        let step = self.matched("move", step);
        for word in ["MOVE", "KEEP", "ALL", "BIT", "MORE", "screen"] {
            rest.meanings.remove(word);
        }
        let plain = ["CAPTION", "LYRIC", "TEXT", "ADD", "MAKE"];
        if rest.slots.is_empty() && rest.meanings.iter().all(|m| plain.contains(&m.as_str())) {
            return Some(vec![step]);
        }
        let mut found = self.fit(&rest)?;
        let looks = ["caption_style", "caption_size", "add_captions"];
        found.iter().all(|m| looks.contains(&m.action)).then(|| {
            found.push(step);
            found
        })
    }

    /// "Keep only the first 30 seconds", "cut it to 0:05-0:20": the rest goes, the end of it first.
    fn kept(&self, meanings: &BTreeSet<&str>, slots: &[Slot]) -> Option<Vec<Match>> {
        // "Blur the background, only the first 3 seconds" has "only" too, and keeps nothing.
        const KEEPS: [&str; 3] = ["ONLYSHOW", "KEEP", "TO"];
        const MORE: [&str; 7] = ["ONLY", "REMOVE", "TRIM", "SHORT", "QUIETER", "MAKE", "ALL"];
        let keeps = meanings.iter().any(|m| KEEPS.contains(m));
        let nothing_else = meanings
            .iter()
            .all(|m| KEEPS.contains(m) || MORE.contains(m));
        let mut spans = slots.iter().filter(|slot| **slot != Slot::Piece);
        let (Some(slot), None) = (spans.next(), spans.next()) else {
            return None;
        };
        let (from, to) = self.stretch(slot).filter(|_| keeps && nothing_else)?;
        let end = super::length(self.scene.project);
        let cut = |from: f64, to: f64| {
            let inputs = [("from", asks::time(from)), ("to", asks::time(to))];
            let inputs = inputs.map(|(id, value)| (id.to_string(), value));
            self.matched("cut_part", inputs.into())
        };
        let rest = [(to, end), (0.0, from)];
        let rest: Vec<Match> = (rest.into_iter())
            .filter(|(from, to)| to - from > 0.05)
            .map(|(from, to)| cut(from, to))
            .collect();
        (!rest.is_empty()).then_some(rest)
    }

    pub(super) fn matched(&self, id: &'static str, inputs: Inputs) -> Match {
        let action = find(id).expect("listed");
        let (said, mut text) = phrase(action, &inputs).unwrap_or((&[], action.name.into()));
        for input in action.inputs.iter().filter(|i| !said.contains(&i.id)) {
            let Some(value) = inputs.get(input.id) else {
                continue;
            };
            let shown = match input.kind {
                InputKind::Choice { options, .. } => options
                    .iter()
                    .find(|(id, _)| id == value)
                    .map_or(value.clone(), |(_, label)| label.to_lowercase()),
                InputKind::Seconds { .. } => {
                    let t = super::parse_seconds(value).unwrap_or_default();
                    match input.id {
                        "at" | "from" => format!("from {}", clock(t)),
                        "to" => format!("to {}", clock(t)),
                        _ => seconds(t),
                    }
                }
                InputKind::Number { .. } => format!("{value}×"),
                InputKind::Text { .. } => quote(value, 40),
                InputKind::File { .. } => match picture::file_name(self.scene.project, value) {
                    name if name.is_empty() => std::path::Path::new(value)
                        .file_name()
                        .map_or(value.clone(), |n| n.to_string_lossy().into_owned()),
                    name => name,
                },
                InputKind::Color { .. } => Color::parse(value).map_or(value.clone(), color_name),
            };
            text.push_str(", ");
            text.push_str(&shown);
        }
        Match {
            action: id,
            inputs,
            text,
        }
    }

    /// The inputs of `action` when the clause asks for it and nothing else.
    fn inputs(
        &self,
        action: &'static Action,
        meanings: &BTreeSet<&str>,
        slots: &[Slot],
    ) -> Option<Inputs> {
        let found = self.taken(action, meanings, slots).or_else(|| {
            let given = self.stand_ins(action);
            let slots = [slots, given.as_slice()].concat();
            (!given.is_empty()).then(|| self.taken(action, meanings, &slots))?
        })?;
        let this = slots.iter().find_map(|slot| match slot {
            Slot::This(clip) => Some(*clip),
            _ => None,
        });
        // "Mute the clip" means one of them as well.
        let clip = ["mute", "cut_part"].contains(&action.id) && meanings.contains("clip");
        match this.or(clip.then_some(true)) {
            Some(named) => self.on_this(action, named, found),
            None => Some(found),
        }
    }

    /// The inputs given beside the words, as the words would have said them.
    fn stand_ins(&self, action: &'static Action) -> Vec<Slot> {
        let input = |id: &str| {
            let input = action.inputs.iter().find(|input| input.id == id)?;
            Some((&input.kind, self.given.get(id)?))
        };
        // A value that is none is refused with the others when the action runs.
        let time = |id: &str| Some(super::parse_seconds(input(id)?.1).unwrap_or_default());
        let text = |id: &str| match input(id)? {
            (InputKind::Text { .. }, value) => Some(value.clone()),
            _ => None,
        };
        let choice = |id: &str| match input(id)? {
            (InputKind::Choice { options, .. }, value) => options
                .iter()
                .find(|(known, _)| known == value)
                .map(|o| o.0),
            _ => None,
        };
        let mut slots = Vec::new();
        if action.inputs.iter().any(|input| input.id == "to") {
            let (from, to) = (time("from"), time("to"));
            let end = super::length(self.scene.project);
            slots
                .extend((from.or(to)).map(|_| Slot::Range(from.unwrap_or(0.0), to.unwrap_or(end))));
        }
        slots.extend(time("at").map(Slot::At));
        slots.extend(time("seconds").map(Slot::For));
        slots.extend(time("length").map(|d| Slot::Length(d, true)));
        slots.extend(
            ["text", "name", "role"]
                .into_iter()
                .filter_map(text)
                .map(Slot::Quote),
        );
        slots.extend(text("phrase").map(Slot::Spoken));
        slots.extend(text("style").map(Slot::Style));
        let sticker = text("sticker").and_then(|name| stickers::find(&name));
        slots.extend(sticker.map(|sticker| Slot::Sticker(sticker.name)));
        slots.extend(input("file").map(|(_, file)| {
            let project = self.scene.project;
            let known = super::inputs::in_project(project, file).and_then(|id| project.asset(id));
            let kind = known.map(|asset| asset.kind);
            let kind = kind.or_else(|| kind_of(std::path::Path::new(file)));
            Slot::File(file.clone(), kind.unwrap_or(AssetKind::Image))
        }));
        slots.extend(
            input("color")
                .and_then(|(_, color)| parse_color(color).ok())
                .map(Slot::Color),
        );
        let places = ["area", "side", "corner"];
        slots.extend(places.into_iter().filter_map(choice).map(Slot::Area));
        if input("x").is_some() {
            slots.push(Slot::Area("center"));
        }
        if action.id == "change_shape" {
            slots.extend(choice("shape").map(Slot::Shape));
        }
        slots.extend(
            input("speed")
                .and_then(|(_, x)| x.parse().ok())
                .map(Slot::Times),
        );
        slots
    }

    /// `inputs` for the clip that "this clip" (`named`) or "this" means: its part of the video or
    /// its moment. None when the action is always about the whole video, which nobody asked for.
    fn on_this(&self, action: &Action, named: bool, mut inputs: Inputs) -> Option<Inputs> {
        let takes = |id: &str| action.inputs.iter().any(|input| input.id == id);
        let fine = match action.id {
            // These find the selected clip, or the one at the playhead, themselves.
            "reverse" | "speed_ramp" | "transition" => true,
            // And these the selected thing over the video.
            "resize" | "keep_moving" | "effect_strength" => true,
            "remove" | "move" | "change_text" => !self.scene.selection.is_empty(),
            // Nothing goes that nobody chose.
            "cut_part" if self.scene.selection.is_empty() => {
                let given = ["from", "to"].iter().any(|id| self.given.contains_key(*id));
                return given.then_some(inputs);
            }
            // Without one these take two seconds.
            "slow_motion" | "speed_up" => !self.scene.selection.is_empty(),
            // A clip has no shape of its own, so "make this vertical" can only mean the video.
            "change_shape" | "check_video" | "start_over" => !named,
            _ => takes("clips"),
        };
        if fine {
            return Some(inputs);
        }
        let project = self.scene.project;
        let item = match self.scene.selection {
            [] => project.main_at(self.scene.at).map(|(_, item)| item),
            [one] => project.item(one),
            _ => None,
        }?;
        let time = |t: f64| ((t * 1000.0).round() / 1000.0).to_string();
        let placed = ["from", "at", "phrase"]
            .iter()
            .any(|id| inputs.contains_key(*id));
        if takes("from") && takes("to") {
            // Only what is on the main track is a part of the video.
            if !placed && !project.main().items.iter().any(|main| main.id == item.id) {
                return None;
            }
            if !placed {
                inputs.insert("from".into(), time(item.start));
                inputs.insert("to".into(), time(item.end()));
            }
        } else if takes("at") {
            if named && !placed && !item.contains(self.scene.at) {
                inputs.insert("at".into(), time(item.start));
            }
        } else {
            return None;
        }
        Some(inputs)
    }

    /// The inputs when every word and value of the clause has a place in `action`.
    fn taken(
        &self,
        action: &'static Action,
        meanings: &BTreeSet<&str>,
        slots: &[Slot],
    ) -> Option<Inputs> {
        let mut ask = Ask {
            rest: meanings.clone(),
            slots: slots
                .iter()
                .filter(|slot| !matches!(slot, Slot::This(_) | Slot::Piece))
                // "For Reels" says nothing new about a vertical edit.
                .filter(|slot| {
                    ["change_shape", "fill_sides"].contains(&action.id) || !self.has_shape(slot)
                })
                .cloned()
                .collect(),
            inputs: Inputs::new(),
        };
        let this = slots.iter().any(|slot| matches!(slot, Slot::This(_)));
        // Trimming music or captions is not taking them out.
        const TRIMMED: [&str; 7] = [
            "cut_pauses",
            "cut_retakes",
            "cut_phrase",
            "make_shorter",
            "clean_voice",
            "filter",
            "effect",
        ];
        if TRIMMED.contains(&action.id) && ask.take("TRIM") {
            ask.rest.insert("REMOVE");
        }
        let takes = |id: &str| action.inputs.iter().any(|input| input.id == id);
        if takes("from") && takes("to") && !self.name_stretch(action.id, &mut ask) {
            return None;
        }
        // "The boring parts where nobody talks"
        if ask.rest.contains("PAUSE") {
            ask.take("boring");
        }
        if let Some(answer) = asks::inputs(self, action.id, &mut ask, this) {
            return answer;
        }
        let time = asks::time;
        let project = self.scene.project;
        // "The text" is the captions, or the titles of a video without them.
        let captions = super::captions::shown(project);
        if ["caption_style", "caption_size", "remove_captions"].contains(&action.id)
            && captions
            && ask.take("LYRIC")
        {
            ask.rest.insert("CAPTION");
        }
        if action.id == "remove_captions"
            && captions
            && super::text::meant(project).next().is_none()
            && ask.take("TEXT")
        {
            ask.rest.insert("CAPTION");
        }
        if ["caption_style", "caption_size"].contains(&action.id)
            && (ask.take("TITLE") || !captions && ask.take("TEXT"))
        {
            if ask.rest.contains("ADD") || super::text::meant(project).next().is_none() {
                return None;
            }
            ask.set("of", "titles".into());
            ask.rest.insert("CAPTION");
        }
        let means = match action.id {
            "caption_style" | "caption_size" => Some("CAPTION"),
            "add_title" => Some("TITLE"),
            _ => None,
        };
        if let Some(means) = means
            && ask.take("TEXT")
        {
            ask.rest.insert(means);
        }
        match action.id {
            "cut_part" => {
                let trim = ask.take("TRIM");
                let end = super::length(project);
                if !ask.rest.contains("REMOVE") && !trim {
                    // "Start the video at 0:05", "end it at “…”"
                    let begins = ask.take("START") | ask.take("STARTWITH");
                    if begins == (ask.take("END") | ask.take("ENDWITH")) {
                        return None;
                    }
                    let at =
                        ask.pull(|s| matches!(s, Slot::At(_) | Slot::Quote(_) | Slot::Spoken(_)));
                    let at = match at? {
                        Slot::At(t) => t,
                        // 'Start with "Hello"' is a hook.
                        Slot::Quote(text) if ask.take("TO") => {
                            let (from, to) = self.when_said(&text)?;
                            if begins { from } else { to }
                        }
                        Slot::Spoken(text) => {
                            let (from, to) = self.when_said(&text)?;
                            if begins { from } else { to }
                        }
                        _ => return None,
                    };
                    let (from, to) = if begins { (0.0, at) } else { (at, end) };
                    ask.set("from", time(from));
                    ask.set("to", time(to));
                    let fits = ask.rest.is_empty() && ask.slots.is_empty() && to - from > 0.05;
                    return fits.then_some(ask.inputs);
                }
                ask.take("REMOVE");
                if ask.rest.contains("TO") {
                    return None;
                }
                let clip = ask.take("clip");
                ask.take("ALL");
                let long = |s: &Slot| matches!(s, Slot::Length(..) | Slot::For(_) | Slot::By(_));
                let span = match ask.pull(|s| matches!(s, Slot::Range(..))) {
                    Some(Slot::Range(a, b)) => Some((a, b)),
                    // "Cut 3 seconds from the start"
                    _ => match ask.pull(long) {
                        Some(Slot::Length(d, _) | Slot::For(d) | Slot::By(d)) => {
                            let first = ask.take("ATSTART") | ask.take("START");
                            match (first, ask.take("ATEND") | ask.take("END")) {
                                (true, false) => Some((0.0, d)),
                                (false, true) => Some((end - d, end)),
                                _ => return None,
                            }
                        }
                        // "Delete this clip"
                        _ if this || clip => None,
                        _ => return None,
                    },
                };
                if let Some((mut a, b)) = span {
                    // To some people trimming to the middle keeps it, and to others it goes.
                    if trim && a > 0.05 && b < end - 0.05 {
                        return None;
                    }
                    // "Delete the last clip" where there is one would leave nothing.
                    if a < 0.05 && b > end - 0.05 {
                        return None;
                    }
                    // "The last 5 seconds" names no exact time, however long the video is.
                    if (end - b).abs() < 0.001 && ((end - a) - (end - a).round()).abs() < 0.001 {
                        a = self.edge(a, 0.15);
                    }
                    ask.set("from", time(a));
                    ask.set("to", time(b));
                }
                return (ask.rest.is_empty() && ask.slots.is_empty()).then_some(ask.inputs);
            }
            "cut_pauses" => {
                ask.take("ALL");
                if ask.take("LONGPAUSE") {
                    ask.take("ONLY");
                    if ["TIGHT", "JUMPCUT", "PAUSE"]
                        .iter()
                        .any(|m| ask.rest.contains(m))
                    {
                        return None;
                    }
                    ask.rest.insert("PAUSE");
                    ask.set("pace", "calm".into());
                }
                if ask.take("TOOMANY") {
                    ask.rest.insert("REMOVE");
                }
                // "Remove the jump cuts" wants fewer cuts.
                let jumps = !ask.rest.contains("REMOVE") && ask.take("JUMPCUT");
                if ask.take("TIGHT") || jumps {
                    ask.set("pace", "tight".into());
                    if ask.rest.is_empty()
                        || ask
                            .rest
                            .iter()
                            .all(|m| ["PAUSE", "MAKE", "REMOVE", "ADD", "BIT"].contains(m))
                    {
                        ask.rest = BTreeSet::from(["PAUSE", "REMOVE"]);
                    }
                }
            }
            "speed_silence" if ask.take("LONGPAUSE") => {
                ask.rest.insert("PAUSE");
            }
            "cut_retakes" => {
                if ask.take("TOOMANY") {
                    ask.rest.insert("REMOVE");
                }
                if ask.rest.contains("RETAKE") {
                    ask.take("FILLER");
                }
                if ask.take("ALL") && ask.rest.contains("RETAKE") {
                    ask.set("which", "all".into());
                }
            }
            "remove_captions" | "remove_music" => {
                ask.take("ALL");
            }
            "cut_phrase" => {
                if !ask.take("REMOVE") {
                    return None;
                }
                let words = match ask.pull(|s| matches!(s, Slot::Spoken(_) | Slot::Quote(_)))? {
                    Slot::Spoken(text) | Slot::Quote(text) => text,
                    _ => unreachable!("pulled by kind"),
                };
                ask.set("phrase", words);
                for (meaning, which) in
                    [("ALL", "all"), ("ONLYFIRST", "first"), ("ONLYLAST", "last")]
                {
                    if ask.take(meaning) {
                        ask.set("which", which.into());
                    }
                }
                return (ask.rest.is_empty() && ask.slots.is_empty()).then_some(ask.inputs);
            }
            "make_shorter" => {
                let bit = ask.take("BIT");
                ask.take("VERSION");
                // "Keep only the best 30 seconds"
                let best = ask.take("BEST");
                let long = ask.slots.iter().any(|s| matches!(s, Slot::Length(..)));
                if long || best {
                    let kept = ["ONLYSHOW", "ONLY", "KEEP"].map(|word| ask.take(word));
                    if best && !long && !kept.contains(&true) {
                        return None;
                    }
                }
                if best {
                    ask.rest.insert("SHORT");
                }
                // "Paikliin mo sa 60 seconds" reads like a moment.
                if ask.rest.contains("SHORT")
                    && let Some(Slot::At(t)) = ask.pull(|s| matches!(s, Slot::At(_)))
                {
                    ask.slots.push(Slot::Length(t, true));
                }
                // "Keep the main points" is how it gets shorter anyway.
                ask.take("GIST");
                let now = super::length(project);
                match ask.pull(|s| matches!(s, Slot::Length(..) | Slot::By(_) | Slot::For(_))) {
                    Some(Slot::Length(d, to)) => {
                        // "cut 30 seconds" takes them out; "cut it to 30 seconds" keeps them.
                        if ask.take("REMOVE") && !to {
                            return None;
                        }
                        ask.take("MAKE");
                        ask.take("SHORT");
                        ask.set("length", time(d));
                        return (ask.rest.is_empty() && ask.slots.is_empty()).then_some(ask.inputs);
                    }
                    Some(Slot::By(d)) if now - d >= 5.0 => {
                        if !ask.take("SHORT") && !ask.take("REMOVE") && !ask.take("MAKE") {
                            return None;
                        }
                        ask.take("MAKE");
                        ask.set("length", time(now - d));
                        return (ask.rest.is_empty() && ask.slots.is_empty()).then_some(ask.inputs);
                    }
                    Some(_) => return None,
                    // "A bit shorter" is a tenth, and not the next length people post.
                    None if bit && now * 0.9 >= 5.0 => {
                        ask.set("length", (now * 0.9).floor().to_string());
                    }
                    None => {}
                }
            }
            "slow_motion" | "speed_up" => {
                let slow = action.id == "slow_motion";
                // Slow motion is for a moment, so that word never means the whole video.
                let moment = ask.take("SLOWMO");
                if moment {
                    ask.rest.insert("SLOW");
                    ask.take("ADD");
                    ask.take("EFFECT");
                }
                let slower = ask.rest.contains("SLOW");
                let changes = slower || ask.rest.contains("FAST");
                let bit = changes && ask.take("BIT");
                let speed = match ask.pull(|s| matches!(s, Slot::Times(_) | Slot::Part(_))) {
                    // "2x slower" is half the speed; "at 0.5x" is it already.
                    Some(Slot::Times(x)) if slow && x > 1.0 && slower => Some(1.0 / x),
                    Some(Slot::Times(x)) => Some(x),
                    Some(Slot::Part(p)) if slower => Some(1.0 - p),
                    // "Speed it up 200%" is twice as fast to most people and three times to some.
                    Some(Slot::Part(p)) if changes && p <= 1.0 => Some(1.0 + p),
                    Some(Slot::Part(p))
                        if ["play", "SPEED"].iter().any(|m| ask.rest.contains(m)) =>
                    {
                        (!changes).then_some(p)
                    }
                    Some(_) => return None,
                    None => None,
                };
                if let Some(x) = speed {
                    if slow != (x < 1.0) || x <= 0.0 {
                        return None;
                    }
                    ask.set("speed", ((x * 100.0).round() / 100.0).to_string());
                    // A speed says which way by itself: "play 0:05 to 0:08 at 2x".
                    if ["MAKE", "SPEED", "play"]
                        .iter()
                        .any(|m| ask.rest.contains(m))
                        || ask.rest.is_empty()
                    {
                        ask.take("MAKE");
                        ask.take("SPEED");
                        ask.take("play");
                        ask.rest.insert(if slow { "SLOW" } else { "FAST" });
                    }
                }
                let mut scoped = this
                    || self
                        .scene
                        .selection
                        .iter()
                        .any(|id| project.main().items.iter().any(|item| item.id == *id));
                if let Some(slot) = ask.pull(|s| {
                    matches!(
                        s,
                        Slot::Range(..)
                            | Slot::At(_)
                            | Slot::Here
                            | Slot::Spoken(_)
                            | Slot::Quote(_)
                    )
                }) {
                    scoped = true;
                    match slot {
                        Slot::Range(a, b) => {
                            ask.set("from", time(a));
                            ask.set("to", time(b));
                        }
                        Slot::Spoken(text) | Slot::Quote(text) => {
                            ask.set("phrase", text);
                        }
                        slot => {
                            let at = if let Slot::At(t) = slot {
                                t
                            } else {
                                self.scene.at
                            };
                            let lasts =
                                match ask.pull(|s| matches!(s, Slot::For(_) | Slot::Length(..))) {
                                    Some(Slot::For(d) | Slot::Length(d, _)) => d,
                                    _ => 2.0,
                                };
                            ask.set("from", time(at));
                            ask.set("to", time(at + lasts));
                        }
                    }
                }
                let placed = ["from", "phrase"]
                    .iter()
                    .any(|id| ask.inputs.contains_key(*id));
                if ask.take("ALL") && !placed || !scoped {
                    if moment || slots.contains(&Slot::Piece) {
                        return None;
                    }
                    // The whole video, by a step that people can still follow. On camera the
                    // voice and the picture go together.
                    for voice in ["VOICE", "AUDIO", "TALKING"] {
                        ask.take(voice);
                    }
                    ask.set("from", "0".into());
                    ask.set("to", time(super::length(project)));
                    if !ask.inputs.contains_key("speed") {
                        let speed = match (slow, bit) {
                            (true, false) => "0.8",
                            (true, true) => "0.9",
                            (false, false) => "1.25",
                            (false, true) => "1.1",
                        };
                        ask.set("speed", speed.into());
                    }
                } else if bit && !ask.inputs.contains_key("speed") {
                    ask.set("speed", if slow { "0.8" } else { "1.25" }.into());
                }
            }
            "add_captions" => {}
            "caption_style" => {
                if !ask.take("CAPTION") && !ask.rest.contains("SUBTITLESTYLE") {
                    return None;
                }
                for verb in ["ADD", "MAKE", "USE", "STYLE"] {
                    ask.take(verb);
                }
                // A style of VeeCut has the name of a look too, and this is about captions.
                if ask
                    .pull(|s| matches!(s, Slot::Style(id) if id == "veecut-arcade"))
                    .is_some()
                {
                    ask.rest.insert("ARCADE");
                }
                let color = ask.pull(|s| matches!(s, Slot::Color(_)));
                if ask.take("HIGHLIGHT") {
                    let Slot::Color(color) = color? else {
                        return None;
                    };
                    ask.set("highlight", color.to_string());
                    ask.take("COLOR");
                    return (ask.rest.is_empty() && ask.slots.is_empty()).then_some(ask.inputs);
                }
                let yellow = color == Some(Slot::Color(COLORS[0].1));
                let big = ask.take("BIG");
                ask.take("FONT");
                if color.is_some() {
                    ask.take("COLOR");
                }
                if ask.rest.contains("MINIMAL") {
                    ask.take("CLEAN");
                }
                let look = match ask.rest.iter().copied().collect::<Vec<_>>().as_slice() {
                    [] if big && color.is_some() => Some("big_yellow"),
                    [] if color.is_some() => None,
                    ["WORDPOP"] if yellow => Some("big_yellow"),
                    ["WORDPOP"] => Some("bold_pop"),
                    ["CLEAN"] if !big => Some("clean"),
                    ["KARAOKE"] if !big => Some("karaoke"),
                    ["MINIMAL"] if !big => Some("minimal"),
                    ["SUBTITLESTYLE"] if !big => Some("subtitle"),
                    ["FIRSTLOOK"] if !big => Some("white_yellow"),
                    ["HYPE"] if !big => Some("hype"),
                    ["CANDY"] if !big => Some("candy"),
                    ["HANDWRITTEN"] if !big => Some("handwritten"),
                    ["ELEGANT"] if !big => Some("elegant"),
                    ["STORYTIME"] if !big => Some("storytime"),
                    ["ARCADE"] if !big => Some("arcade"),
                    _ => return None,
                };
                if let Some(look) = look {
                    ask.set("style", look.into());
                }
                if let Some(Slot::Color(color)) = color
                    && !(yellow && look == Some("big_yellow"))
                {
                    ask.set("color", color.to_string());
                }
                return ask.slots.is_empty().then_some(ask.inputs);
            }
            "caption_size" => {
                let size = ask.take("SIZE");
                ask.take("BIT");
                ask.take("MORE");
                // "Set the caption size to 0.056", a part of the height.
                let part = |s: &Slot| matches!(s, Slot::Times(x) if (0.02..=0.12).contains(x));
                if size && let Some(Slot::Times(x)) = ask.pull(part) {
                    ask.set("height", x.to_string());
                    let known = ask.take("CAPTION");
                    ask.take("MAKE");
                    let fits = known && ask.rest.is_empty() && ask.slots.is_empty();
                    return fits.then_some(ask.inputs);
                }
                if ask.rest.contains("BIG") {
                    ask.set("size", "bigger".into());
                } else if ask.take("SMALL") {
                    ask.set("size", "smaller".into());
                    ask.rest.insert("BIG");
                }
            }
            // Read in word order by `respelled` and `hide_text`, never by the example patterns.
            "fix_word" | "hide_text" => return None,
            "add_hook" => {
                ask.take("ATSTART");
                let text = ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_)));
                if let Some(Slot::Quote(text) | Slot::Written(text)) = text {
                    ask.set("text", text);
                    if ask.take("STARTWITH") {
                        ask.rest.insert("HOOK");
                    }
                }
            }
            "add_title" => {
                let titled = ask.rest.contains("TITLE");
                match ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_))) {
                    Some(Slot::Quote(text) | Slot::Written(text)) => ask.set("text", text),
                    // Without words it is there to be typed over.
                    _ if titled => {}
                    _ => return None,
                }
                // A new one is big.
                if ask.rest.contains("ADD") {
                    ask.take("BIG");
                }
                if ask.take("ATSTART") {
                    ask.set("at", "0".into());
                } else if titled && ask.take("ATEND") {
                    ask.set("at", time((super::length(project) - 3.0).max(0.0)));
                }
                match ask.pull(|s| matches!(s, Slot::Area("top" | "center" | "bottom"))) {
                    Some(Slot::Area("center")) => ask.set("place", "middle".into()),
                    Some(Slot::Area("bottom")) => ask.set("place", "bottom".into()),
                    _ => {}
                }
                match ask.pull(|s| matches!(s, Slot::At(_) | Slot::Here | Slot::Range(..))) {
                    Some(Slot::At(t)) => {
                        ask.set("at", time(t));
                    }
                    Some(Slot::Range(a, b)) => {
                        ask.set("at", time(a));
                        ask.set("seconds", time(b - a));
                    }
                    _ => {}
                }
                if let Some(Slot::For(d)) = ask.pull(|s| matches!(s, Slot::For(_))) {
                    ask.set("seconds", time(d));
                }
                // 'Put "Day 1" at 0:05' needs no word for it.
                if ask.rest.len() == 1 && ask.rest.contains("ADD") && ask.inputs.contains_key("at")
                {
                    ask.rest.insert("TITLE");
                }
            }
            "add_sticker" => {
                let Slot::Sticker(name) = ask.pull(|s| matches!(s, Slot::Sticker(_)))? else {
                    unreachable!("pulled by kind");
                };
                ask.set("sticker", name.into());
                if ask.take("ATSTART") {
                    ask.set("at", "0".into());
                } else if ask.take("ATEND") {
                    ask.set("at", time((super::length(project) - 3.0).max(0.0)));
                }
                // "A heart when she says love"
                if let Some(Slot::Spoken(words)) = ask.pull(|s| matches!(s, Slot::Spoken(_))) {
                    ask.set("at", time(self.when_said(&words)?.0));
                }
                match ask.pull(|s| matches!(s, Slot::At(_) | Slot::Here | Slot::Range(..))) {
                    Some(Slot::At(t)) => ask.set("at", time(t)),
                    Some(Slot::Range(a, b)) => {
                        ask.set("at", time(a));
                        ask.set("seconds", time(b - a));
                    }
                    _ => {}
                }
                if let Some(Slot::For(d)) = ask.pull(|s| matches!(s, Slot::For(_))) {
                    ask.set("seconds", time(d));
                }
            }
            "name_tag" => {
                // Where it goes anyway.
                ask.pull(|s| matches!(s, Slot::Area("bottom" | "bottom_left" | "left")));
                let mut texts = Vec::new();
                while let Some(Slot::Quote(text) | Slot::Written(text)) =
                    ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_)))
                {
                    texts.push(text);
                }
                let (name, role) = match texts.as_slice() {
                    [both] => match both
                        .split_once(", ")
                        .or_else(|| both.split_once(" - "))
                        .or_else(|| both.split_once(" as "))
                    {
                        Some((name, role)) => (name.to_string(), Some(role.to_string())),
                        None => (both.clone(), None),
                    },
                    [name, role] => (name.clone(), Some(role.clone())),
                    _ => return None,
                };
                ask.set("name", name.trim().to_string());
                if let Some(role) = role {
                    // "Ana Cruz, put it on the left" is no role.
                    if matches!(known(&lex(&role)).0, Known::Meaning(m) if DEEDS.contains(&m)) {
                        return None;
                    }
                    ask.set("role", role.trim().to_string());
                }
                if ask.take("ATSTART") {
                    ask.set("at", "0".into());
                }
                // "In the first three seconds"
                let when = ask.pull(|s| matches!(s, Slot::At(_) | Slot::Range(..)));
                if let Some(Slot::At(t) | Slot::Range(t, _)) = when {
                    ask.set("at", time(t));
                }
            }
            "end_card" => {
                let ends = ask.take("ATEND");
                let text = ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_)));
                if let Some(Slot::Quote(text) | Slot::Written(text)) = text {
                    ask.set("text", text);
                    if ask.rest.contains("ADD") && ask.take("END") {
                        ask.rest.insert("ENDCARD");
                    }
                    // A title at the end stays a title.
                    if ends && !ask.rest.contains("TITLE") {
                        ask.rest.insert("ENDCARD");
                    }
                }
                if let Some(Slot::For(d)) = ask.pull(|s| matches!(s, Slot::For(_))) {
                    ask.set("seconds", time(d));
                }
                ask.take("ATEND");
                if ask.take("ENDWITH") {
                    ask.rest.extend(["ADD", "ENDCARD"]);
                }
            }
            "add_music" => {
                // "A little music" is still one song.
                ask.take("BIT");
                ask.take("DUCK");
                ask.take("UNDER");
                if let Some(Slot::File(file, kind)) = ask.pull(|s| matches!(s, Slot::File(..))) {
                    if kind != AssetKind::Audio {
                        return None;
                    }
                    if ask.take("play") {
                        ask.rest.insert("ADD");
                    }
                    ask.set("file", file);
                    ask.rest.insert("MUSIC");
                } else {
                    // "Change the music to something calm", "mas chill na music"
                    let other = ask.rest.contains("MUSIC") && ask.take("MAKE");
                    let more = ask.rest.contains("MUSIC") && ask.take("MORE");
                    // "Add a beat" is music too, and "something calm" is not. Two words for one
                    // kind of music are fine: "spacey and calm".
                    let beds = [
                        ("PADS", "pads", true),
                        ("PLUCKS", "plucks", true),
                        ("LIGHTBEAT", "beat", true),
                        ("BEAT", "beat", true),
                        ("NIGHTFOREST", "forest", true),
                        ("CALM", "pads", false),
                        ("GENTLE", "plucks", false),
                        ("HAPPY", "beat", false),
                        ("ARCADE", "arcade", true),
                    ];
                    for (word, bed, music) in beds {
                        if ask.inputs.get("bed").is_none_or(|known| known == bed) && ask.take(word)
                        {
                            ask.set("bed", bed.into());
                            if music {
                                ask.rest.insert("MUSIC");
                            }
                        }
                    }
                    // "Make it more energetic with upbeat music"
                    if ask.inputs.get("bed").is_some_and(|bed| bed == "beat") && ask.take("PUNCHY")
                    {
                        ask.take("MAKE");
                        ask.take("MORE");
                    }
                    if other || more {
                        if !ask.inputs.contains_key("bed") {
                            return None;
                        }
                        ask.rest.insert("ADD");
                    }
                }
            }
            "add_sounds" => {
                ask.take("ONTEXT");
            }
            "picture_here" => {
                let file = ask.pull(|s| matches!(s, Slot::File(..)));
                let side = ask.pull(|s| matches!(s, Slot::Area(_)));
                let when = ask.pull(|s| {
                    matches!(
                        s,
                        Slot::At(_) | Slot::Here | Slot::Spoken(_) | Slot::Range(..)
                    )
                });
                let lasts = ask.pull(|s| matches!(s, Slot::For(_)));
                match file {
                    Some(Slot::File(file, kind)) => {
                        let bare =
                            side.is_none() && when.is_none() && !ask.rest.contains("ATSTART");
                        if kind == AssetKind::Audio || kind == AssetKind::Video && bare {
                            return None;
                        }
                        ask.set("file", file);
                    }
                    _ => {
                        // "this picture" is the one nothing shows yet.
                        if !ask.rest.contains("PICTURE") {
                            return None;
                        }
                        let pictures: Vec<&str> = picture::unused(project)
                            .into_iter()
                            .filter(|id| {
                                project
                                    .asset(id)
                                    .is_some_and(|a| a.kind == AssetKind::Image)
                            })
                            .collect();
                        let [only] = pictures.as_slice() else {
                            return None;
                        };
                        ask.set("file", (*only).to_string());
                    }
                }
                ask.rest.insert("PICTURE");
                ask.rest.insert("ADD");
                // As B-roll it covers the speaker for that long.
                let covers = when.is_some() && ask.take("BROLL");
                match side {
                    None if covers => ask.set("side", "full".into()),
                    None => {}
                    Some(Slot::Area(side @ ("left" | "right" | "top" | "bottom" | "full"))) => {
                        ask.set("side", side.into());
                    }
                    Some(_) => return None,
                }
                match when {
                    None if ask.take("ATSTART") => {
                        ask.set("at", "0".into());
                    }
                    Some(Slot::At(t)) => {
                        ask.set("at", time(t));
                    }
                    Some(Slot::Spoken(text)) => {
                        ask.set("phrase", text);
                    }
                    Some(Slot::Range(a, b)) => {
                        ask.set("at", time(a));
                        ask.set("seconds", time(b - a));
                    }
                    _ => {}
                }
                if let Some(Slot::For(d)) = lasts {
                    ask.set("seconds", time(d));
                }
            }
            "add_broll" => {
                ask.take("MORE");
                ask.take("TALKING");
                match ask.pull(|s| matches!(s, Slot::File(..))) {
                    Some(Slot::File(file, kind)) if kind != AssetKind::Audio => {
                        if kind == AssetKind::Image && !ask.rest.contains("BROLL") {
                            return None;
                        }
                        ask.set("file", file);
                        ask.take("USE");
                        ask.take("clip");
                        ask.rest.insert("BROLL");
                        ask.rest.insert("ADD");
                    }
                    Some(_) => return None,
                    // Without footage the action says what is missing.
                    None => {}
                }
            }
            "hide_this" => {
                match ask.pull(|s| matches!(s, Slot::Area(_)))? {
                    Slot::Area("full") => return None,
                    Slot::Area(area) => ask.set("area", area.into()),
                    _ => unreachable!("pulled by kind"),
                };
                match ask.pull(|s| matches!(s, Slot::Range(..) | Slot::At(_))) {
                    Some(Slot::Range(a, b)) => {
                        ask.set("from", time(a));
                        ask.set("to", time(b));
                    }
                    Some(_) => return None,
                    None => {}
                }
            }
            "blur_background" | "remove_background" => {
                // Nobody stands in front of that one: see the action `background`.
                if project.track(SCENERY).is_some() {
                    return None;
                }
                if let Some(Slot::Range(from, to)) = ask.pull(|s| matches!(s, Slot::Range(..))) {
                    ask.set("from", time(from));
                    ask.set("to", time(to));
                }
                if action.id == "blur_background" {
                    if ask.take("SHARPAGAIN")
                        || ask.rest == BTreeSet::from(["REMOVE", "HIDE", "BACKGROUND"])
                    {
                        ask.set("strength", "off".into());
                        ask.rest = BTreeSet::from(["HIDE", "BACKGROUND"]);
                    } else if ask.take("BIT") || ask.take("SMALL") {
                        ask.set("strength", "soft".into());
                    } else if ask.take("MORE") {
                        ask.set("strength", "strong".into());
                    }
                } else {
                    // "Use beach.jpg as my background", "make the background white".
                    let behind =
                        ask.pull(|s| matches!(s, Slot::File(_, AssetKind::Image) | Slot::Color(_)));
                    let new = behind.is_some();
                    match behind {
                        Some(Slot::File(file, _)) => {
                            // "As background" means music, but not with a picture.
                            if ask.take("MUSIC") {
                                ask.rest.insert("BACKGROUND");
                            }
                            ask.take("PICTURE");
                            ask.set("file", file);
                        }
                        Some(Slot::Color(color)) if super::cuts::on_camera(project) => {
                            ask.take("COLOR");
                            ask.set("color", color.to_string());
                        }
                        Some(_) => return None,
                        None => {}
                    }
                    if new {
                        for word in ["MAKE", "USE", "ADD", "REMOVE", "replace", "swap"] {
                            ask.take(word);
                        }
                        ask.rest.insert("REMOVE");
                    }
                }
            }
            "change_shape" => {
                let Some(Slot::Shape(shape)) = ask.pull(|s| matches!(s, Slot::Shape(_))) else {
                    return None;
                };
                // "Vertical 9:16 for TikTok" says it three times.
                while ask.pull(|s| *s == Slot::Shape(shape)).is_some() {}
                ask.set("shape", shape.into());
                ask.take("PLATFORM");
                ask.take("VERSION");
                ask.take("MAKE");
                let blurred = ask.take("HIDE");
                let bars = ask.take("BARS") | ask.take("SIDE");
                if ask.take("WHOLE") || bars {
                    if blurred && !bars {
                        return None;
                    }
                    let fill = if bars && !blurred { "bars" } else { "whole" };
                    ask.set("fill", fill.into());
                } else if blurred {
                    return None;
                }
                return (ask.rest.is_empty() && ask.slots.is_empty()).then_some(ask.inputs);
            }
            "cinematic" => {
                ask.take("MORE");
                if ask.rest.contains("CINEMATIC") {
                    ask.take("STYLE");
                }
                if ask.take("BARS") {
                    ask.set("bars", "on".into());
                }
                if ask.take("BIT") {
                    ask.set("strength", "soft".into());
                }
            }
            "apply_style" => {
                let Some(Slot::Style(style)) = ask.pull(|s| matches!(s, Slot::Style(_))) else {
                    return None;
                };
                ask.set("style", style);
                for word in ["USE", "ADD", "MAKE", "STYLE"] {
                    ask.take(word);
                }
                return (ask.rest.is_empty() && ask.slots.is_empty()).then_some(ask.inputs);
            }
            "punch_ins" => {
                // "Less zoom", "bawasan ang zoom", "zoom in a little", and not "a bit more zoom"
                let bit = ask.take("BIT") & !ask.take("MORE");
                if ask.take("LESS") | ask.take("TRIM") | bit {
                    ask.set("strength", "soft".into());
                }
                // "Zoom in on me" alone is one zoom at one moment.
                if ask.take("TALKING") {
                    ask.take("ONFACE");
                }
                // And "zoom in on my face at 0:05" says which.
                let moment = |s: &Slot| {
                    matches!(
                        s,
                        Slot::At(_) | Slot::Here | Slot::Spoken(_) | Slot::Range(..)
                    )
                };
                let once = match ask.pull(moment) {
                    Some(Slot::Spoken(text)) => Some(("phrase", text)),
                    Some(Slot::At(t)) => Some(("at", time(t))),
                    Some(Slot::Range(a, b)) => {
                        ask.set("seconds", time(b - a));
                        Some(("at", time(a)))
                    }
                    Some(_) => Some(("at", time(self.scene.at))),
                    None if ask.take("ATSTART") => Some(("at", time(0.0))),
                    None if ask.take("ATEND") => {
                        let last = self.scene.project.duration() - 2.5;
                        Some(("at", time(last.max(0.0))))
                    }
                    None => None,
                };
                if let Some((id, value)) = once {
                    ask.set(id, value);
                    ask.take("FACE");
                    ask.take("ONFACE");
                    if let Some(Slot::For(d)) = ask.pull(|s| matches!(s, Slot::For(_))) {
                        ask.set("seconds", time(d));
                    }
                }
            }
            _ => {}
        }
        if !ask.slots.is_empty() {
            return None;
        }
        let ways = &PATTERNS.iter().find(|(a, _)| a.id == action.id)?.1;
        ways.iter()
            .any(|way| {
                way.len() == ask.rest.len() && way.iter().all(|m| ask.rest.contains(m.as_str()))
            })
            .then_some(ask.inputs)
    }

    /// "change “Cold” to “GOLD”", "it says “Cold” but I said “GOLD”", "it's “GOLD”, not “Cold”". With
    /// the voice in it, as in "have the voice say “GOLD” instead of “Cold”", it reads that again.
    fn respelled_quotes(&self, words: &[Lexeme]) -> Option<Match> {
        const VOICE: &[&str] = &["voice", "narrator", "boses"];
        const ABOUT: &[&str] = &[
            "change",
            "replace",
            "fix",
            "correct",
            "spell",
            "spelled",
            "spelling",
            "should",
            "word",
            "words",
            "say",
            "says",
            "said",
            "heard",
            "hears",
            "caption",
            "captions",
            "subtitle",
            "subtitles",
            "everywhere",
            "instead",
            "wrong",
            "actually",
            "must",
            "read",
            "reads",
            "palitan",
            "itama",
            "ayusin",
            "dapat",
            "mali",
            "hindi",
            "not",
            "but",
            "pero",
            "lahat",
            "all",
            "salitang",
            "sinabi",
            "sabi",
            "sabihin",
            "what",
            "have",
        ];
        const TURNED: &[&str] = &["not", "hindi", "instead"];
        let quotes: Vec<usize> = (0..words.len()).filter(|&i| words[i].quoted).collect();
        let &[first, second] = quotes.as_slice() else {
            return None;
        };
        let around = || words.iter().filter(|w| !w.quoted).map(|w| w.word.as_str());
        let voiced = around().any(|w| VOICE.contains(&w));
        let known = |w| ABOUT.contains(&w) || FILLING.contains(&w) || VOICE.contains(&w);
        if !around().all(known) || !around().any(|w| ABOUT.contains(&w)) {
            return None;
        }
        // "GOLD, not Cold" names the right word first, and so does "it heard GOLD as Cold".
        let turned = words[first..second]
            .iter()
            .any(|w| TURNED.contains(&w.word.as_str()) || w.word == "as");
        let (wrong, right) = if turned {
            (second, first)
        } else {
            (first, second)
        };
        Some(self.matched(
            if voiced { "say_instead" } else { "fix_word" },
            Inputs::from([
                ("wrong".into(), words[wrong].raw.clone()),
                ("right".into(), words[right].raw.clone()),
            ]),
        ))
    }

    /// "Another voice", "change the voice to a man", "ibang boses naman", "use Miles's voice": who
    /// reads the script of a video without a camera.
    fn other_voice(&self, words: &[Lexeme]) -> Option<Match> {
        const VOICE: &[&str] = &["voice", "voices", "narrator", "boses"];
        const MAN: &[&str] = &[
            "man",
            "man's",
            "male",
            "guy",
            "lalaki",
            "lalake",
            "panlalaki",
        ];
        const WOMAN: &[&str] = &["woman", "woman's", "female", "lady", "babae", "pambabae"];
        const OTHER: &[&str] = &[
            "another",
            "other",
            "different",
            "new",
            "change",
            "swap",
            "switch",
            "palitan",
            "ibahin",
            "ibang",
            "iba",
        ];
        const ASKED: &[&str] = &["use", "make", "try", "gawing", "gawin", "gamitin", "read"];
        if !self.scene.project.main().items.is_empty() || words.iter().any(|w| w.quoted) {
            return None;
        }
        let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.word.as_str()));
        if !has(VOICE) {
            return None;
        }
        let known = [VOICE, MAN, WOMAN, OTHER, ASKED, FILLING].concat();
        // As it was typed: "Miles" is no misspelled "smiles".
        let rest = words.iter().filter(|w| !known.contains(&w.word.as_str()));
        let rest: Vec<String> = rest.map(|w| w.raw.to_lowercase()).collect();
        let rest = rest.join(" ");
        let named = crate::speak::voices().into_iter().map(|voice| voice.name);
        let named = named
            .into_iter()
            .find(|name| name.to_lowercase() == rest.trim_end_matches("'s"));
        let who = match (has(MAN), has(WOMAN)) {
            _ if !rest.is_empty() => Some(named?),
            (true, false) => Some("man".into()),
            (false, true) => Some("woman".into()),
            _ => None,
        };
        if who.is_none() && !has(OTHER) {
            return None;
        }
        let who = who.map(|who| ("voice".to_owned(), who));
        Some(self.matched("change_voice", who.into_iter().collect()))
    }

    /// "change Cold to GOLD", "Cold should be GOLD", "it's GOLD, not Cold", without quotes: only
    /// when the captions or titles show the wrong word, and it is no word for something else here.
    fn respelled(&self, words: &[Lexeme]) -> Option<Match> {
        if words.iter().any(|w| w.quoted) {
            return self.respelled_quotes(words);
        }
        let words = without_the_caption(words);
        let lower: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
        let signs = |c: char| ",;:.!?()[]…".contains(c);
        let text = |range| as_typed(words, range).trim_matches(signs).to_string();
        let there = |range| shown(self.scene, &text(range));
        let (wrong, right, outright) = correction(&lower, &there)?;
        // "GOLD, not Cold" could be about many things, so that both have to be short.
        let most = if outright { 12 } else { 2 };
        if wrong.is_empty()
            || wrong.len() > most
            || right.is_empty()
            || right.len() > most
            || right.len() > 4 && goes_on(&words[right.clone()])
            || NO_WORDS.contains(&lower[right.start])
        {
            return None;
        }
        let small = words[wrong.clone()]
            .iter()
            .all(|w| FILLING.contains(&w.word.as_str()) && w.word != "veecut");
        let means = |range: &std::ops::Range<usize>| -> Vec<&'static str> {
            let stems: Vec<String> = words[range.clone()].iter().map(|w| stem(&w.word)).collect();
            let runs = (1..=stems.len()).flat_map(|n| stems.windows(n));
            runs.filter_map(|run| DICTIONARY.forms.get(run).copied())
                .collect()
        };
        // "Change the music to …" is about the music, however often the word is said. How
        // something looks can be a word too: "Cold", when "GOLD" is no wish. Three words that stand
        // there like that are meant as they are.
        let (old, new) = (means(&wrong), means(&right));
        let whole = outright && wrong.len() >= 3;
        if small
            || !whole && old.iter().any(|meaning| !QUALITIES.contains(meaning))
            || !whole && !new.is_empty() && !(old.is_empty() && outright)
        {
            return None;
        }
        // "Change yellow to green", "replace the earth with earth.jpg"
        let color = |range: &std::ops::Range<usize>| {
            let name = lower[range.clone()].join(" ");
            COLORS.iter().any(|(known, _)| *known == name)
        };
        let file = |range: &std::ops::Range<usize>| {
            matches!(self.value(&words[range.clone()]), Some((Slot::File(..), _)))
        };
        let (wrong_text, right_text) = (text(wrong.clone()), text(right.clone()));
        if color(&wrong) && color(&right) || file(&right) || !shown(self.scene, &wrong_text) {
            return None;
        }
        Some(self.matched(
            "fix_word",
            Inputs::from([("wrong".into(), wrong_text), ("right".into(), right_text)]),
        ))
    }
}

/// `words` of a correction without what says where it is: "fix the captions, its GOLD not Cold",
/// "… in the captions please".
fn without_the_caption(mut words: &[Lexeme]) -> &[Lexeme] {
    const ABOUT: [&str; 24] = [
        "everywhere",
        "please",
        "pls",
        "po",
        "caption",
        "captions",
        "subtitle",
        "subtitles",
        "text",
        "in",
        "the",
        "sa",
        "ng",
        "yung",
        "ang",
        "lahat",
        "fix",
        "correct",
        "ayusin",
        "itama",
        "mo",
        "word",
        "spelling",
        ",",
    ];
    while let Some((last, rest)) = words.split_last()
        && ABOUT.contains(&last.word.as_str())
    {
        words = rest;
    }
    let comma = words.iter().position(|w| w.word == ",");
    match comma {
        Some(at) if words[..at].iter().all(|w| ABOUT.contains(&w.word.as_str())) => {
            &words[at + 1..]
        }
        _ => words,
    }
}

/// The wrong and the right word of a correction, and whether it is one outright: "change Cold to
/// GOLD", and not only "GOLD, not Cold". `there` tells whether words are in the captions or titles.
fn correction(
    lower: &[&str],
    there: &dyn Fn(std::ops::Range<usize>) -> bool,
) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>, bool)> {
    const NAMES: [&str; 17] = [
        "the", "word", "words", "yung", "ang", "salitang", "name", "pangalan", "mo", "title",
        "text", "caption", "hook", "headline", "pamagat", "line", "linyang",
    ];
    const LEADS: [&str; 16] = [
        "it", "it's", "its", "is", "should", "be", "say", "spelled", "of", "i", "said", "dapat",
        "ay", "yan", "yung", "ang",
    ];
    let end = lower.len();
    let past = |from: usize, small: &[&str]| {
        let rest = lower.get(from..).unwrap_or_default();
        from + rest.iter().take_while(|w| small.contains(w)).count()
    };
    let find = |wanted: &[&str], from: usize| (from..end).find(|&i| wanted.contains(&lower[i]));
    // Without what only holds the words together at their end.
    let until = |from: usize, mut to: usize| {
        while to > from && [",", "dapat", "is", "ay"].contains(&lower[to - 1]) {
            to -= 1;
        }
        from..to
    };
    let start = past(
        0,
        &["please", "pls", "paki", "can", "you", "could", "and", ","],
    );
    let first = *lower.get(start)?;
    if ["change", "replace", "fix", "correct", "palitan", "itama"].contains(&first) {
        let from = past(start + 1, &NAMES);
        // "Built piece by piece to Built by hand": the most words that stand there like that.
        let ways: [&[&str]; 2] = [&["to", "with", "into", "ng", "sa"], &["by"]];
        let splits = |ways: &'static [&str]| {
            let splits = (from + 1..end).rev();
            splits.filter(move |&i| ways.contains(&lower[i]))
        };
        let to = ways
            .into_iter()
            .flat_map(splits)
            .find(|to| there(from..*to));
        let to = to.or_else(|| find(&ways.concat(), from + 1))?;
        return Some((from..to, until(to + 1, end), true));
    }
    // "It says Cold but it's GOLD", "the captions say Cold instead of GOLD"
    if let Some(says) = find(&["says", "say", "said"], start).filter(|at| *at <= start + 3)
        && let Some(but) = find(&["but", "instead", "pero"], says + 2)
    {
        return Some((
            until(says + 1, but),
            until(past(but + 1, &LEADS), end),
            true,
        ));
    }
    // "Mali yung Cold, GOLD dapat", "hindi Cold, GOLD"
    if ["mali", "hindi", "not", "wrong"].contains(&first) {
        let from = past(start + 1, &NAMES);
        let to = find(&[",", "kundi", "but", "it's", "its", "dapat"], from + 1)?;
        let right = past(to + 1, &[&LEADS[..], &[","]].concat());
        return Some((until(from, to), until(right, end), first == "mali"));
    }
    // "It's GOLD, not Cold", "dapat GOLD hindi Cold"
    let lead = past(start, &LEADS);
    if let Some(not) = find(&["not", "hindi"], lead + 1) {
        let wrong = past(not + 1, &NAMES);
        return Some((until(wrong, end), until(lead, not), lead > start));
    }
    // "Cold should be GOLD", "Cold dapat GOLD"
    let should = lower.windows(2).position(|w| w == ["should", "be"]);
    let (mid, len) = match should {
        Some(at) => (at, 2),
        None => (find(&["dapat"], start + 1)?, 1),
    };
    let from = past(start, &NAMES);
    Some((
        until(from, mid.max(from)),
        until(past(mid + len, &["ay"]), end),
        true,
    ))
}

fn is_sticker(word: &Lexeme) -> bool {
    let kinds = ["sticker", "stickers", "emoji", "emojis", "emoticon"];
    !word.quoted && kinds.contains(&word.word.as_str())
}

/// The sticker named beside the word: "a fire sticker", "sticker na apoy". Its name, and the
/// other words of the clause.
fn named_sticker(words: &[Lexeme]) -> Option<(&'static str, Vec<Lexeme>)> {
    const SMALL: &[&str] = &["a", "an", "the", "of", "na", "ng", "ang", "sa", "mga"];
    let at = words.iter().position(is_sticker)?;
    let small = |i: usize| SMALL.contains(&words[i].word.as_str());
    let named = |range: std::ops::Range<usize>| {
        // "Put a sticker on it" names none.
        if words[range.clone()]
            .iter()
            .all(|w| FILLING.contains(&w.word.as_str()))
        {
            return None;
        }
        let text: Vec<&str> = words[range.clone()]
            .iter()
            .map(|w| w.raw.as_str())
            .collect();
        Some((stickers::find(&text.join(" "))?.name, range))
    };
    // The most words that name one, so that "red heart" is not any heart.
    let before = (at.saturating_sub(4)..at).filter(|&from| !small(from));
    let after = (at + 2..=words.len().min(at + 6)).rev();
    let (name, range) = before
        .map(|from| from..at)
        .chain(after.filter(|&to| !small(to - 1)).map(|to| at + 1..to))
        .find_map(named)?;
    let rest = [&words[..range.start], &words[range.end..]].concat();
    Some((name, rest))
}

/// "Add an arrow", "lagyan ng puso": a sticker by its name alone.
fn bare_sticker(words: &[Lexeme]) -> Option<(&'static str, Vec<Lexeme>)> {
    let (mut i, mut adds) = (0, false);
    while i < words.len() {
        match known(&words[i..]) {
            (Known::Meaning("ADD"), used) => (i, adds) = (i + used, true),
            (Known::Small, used) => i += used,
            _ => break,
        }
    }
    let named = |to: usize| {
        let text: Vec<&str> = words.get(i..to)?.iter().map(|w| w.word.as_str()).collect();
        let text = text.join(" ");
        let sticker = SIGNS
            .contains(&text.as_str())
            .then(|| stickers::find(&text))??;
        Some((sticker.name, [&words[..i], &words[to..]].concat()))
    };
    named(i + 2).or_else(|| named(i + 1)).filter(|_| adds)
}

/// Whether `before` ends in one of `ways` after a verb that takes something away: "cut to", "trim
/// the video to the". What follows is a place in the video then, not what goes.
fn points(before: &[Lexeme], ways: &[&str]) -> bool {
    let small = [
        "the", "a", "an", "my", "yung", "ang", "mga", "na", "part", "point", "moment",
    ];
    let way = before
        .iter()
        .rposition(|w| w.quoted || !small.contains(&w.word.as_str()));
    let Some(way) = way.filter(|&at| ways.contains(&before[at].word.as_str())) else {
        return false;
    };
    let mut i = 0;
    while i < way {
        let (found, used) = known(&before[i..way]);
        if matches!(found, Known::Meaning(meaning) if AWAY.contains(&meaning)) {
            return true;
        }
        i += used;
    }
    false
}

/// Whether another request follows in the same breath: "… that says Demo tapos lagyan ng music".
fn goes_on(words: &[Lexeme]) -> bool {
    let place = |next: Option<&Lexeme>| {
        next.is_some_and(|w| w.word == "the" || w.word.starts_with(|c: char| c.is_ascii_digit()))
    };
    words.iter().enumerate().any(|(i, w)| {
        // "At the start" is a place, and not the Tagalog word for "and".
        let joins = JOINS.contains(&w.word.as_str()) && w.word != ",";
        joins && !(w.word == "at" && place(words.get(i + 1))) && {
            let mut i = i + 1;
            let mut asks = false;
            while i < words.len() {
                let (known, used) = meaning(&words[i..]);
                asks |= known.is_some_and(|m| m.chars().all(char::is_uppercase));
                i += used;
            }
            asks
        }
    })
}

/// What can hold words on the screen, or read them out.
const HOLDS_TEXT: [&str; 12] = [
    "TITLE",
    "HOOK",
    "NAMETAG",
    "ENDCARD",
    "ENDWITH",
    "STARTWITH",
    "TEXT",
    "CAPTION",
    "LYRIC",
    "VOICEOVER",
    "VOICE",
    "READ",
];

fn any_meaning(words: &[Lexeme], wanted: &[&str]) -> bool {
    let mut i = 0;
    while i < words.len() {
        let (found, used) = known(&words[i..]);
        if matches!(found, Known::Meaning(m) if wanted.contains(&m)) {
            return true;
        }
        i += used;
    }
    false
}

/// Whether what follows a colon behind `words` is text: "title: Day 1", and not "bigger captions:
/// make them yellow too". A new title may be big: "add a big title: Day 1".
fn takes_text(words: &[Lexeme]) -> bool {
    let changed = any_meaning(words, &["SIZE", "COLOR", "MOVE", "REMOVE"])
        || any_meaning(words, &["BIG", "SMALL"]) && !any_meaning(words, &["ADD"]);
    any_meaning(words, &HOLDS_TEXT) && !changed
}

/// "Delete everything except the first 10 seconds" as what it keeps: "keep only the first 10
/// seconds".
fn all_but(mut words: Vec<Lexeme>) -> Vec<Lexeme> {
    let is = |w: &Lexeme, list: &[&str]| !w.quoted && list.contains(&w.word.as_str());
    let pair = words.windows(2).position(|pair| {
        is(&pair[0], &["everything", "all", "lahat"]) && is(&pair[1], &["except", "but", "maliban"])
    });
    let Some(all) = pair else { return words };
    let small = |w: &&Lexeme| FILLING.contains(&w.word.as_str());
    let verb = all - words[..all].iter().rev().take_while(small).count();
    let goes = |w: &[Lexeme]| matches!(known(w).0, Known::Meaning("REMOVE" | "TRIM"));
    if verb == 0 || !goes(&words[verb - 1..verb]) {
        return words;
    }
    for (at, word) in [(all, "keep"), (all + 1, "only")] {
        words[at].word = word.into();
    }
    words.drain(verb - 1..all);
    words
}

/// Whether a request begins with when: "when she says dramatic, zoom in".
fn says_when(words: &[Lexeme]) -> bool {
    let words = words.iter().map(|w| w.word.as_str());
    let words: Vec<&str> = words
        .skip_while(|word| OPENERS.contains(word))
        .map(as_speaker)
        .collect();
    let leads = |lead: &&str| words.starts_with(&lead.split(' ').collect::<Vec<_>>());
    SPOKEN.iter().any(|lead| leads(lead))
}

/// "The title", "yung text": something on the video that is there already.
fn the_text(pair: &[Lexeme]) -> bool {
    const THERE: [&str; 6] = ["TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD", "STICKER"];
    ["the", "my", "yung", "ang", "ung"].contains(&pair[0].word.as_str())
        && matches!(known(&pair[1..]).0, Known::Meaning(m) if THERE.contains(&m))
}

/// "Put the title at the bottom" and "text sa baba" move what is there, and "put a title at the
/// bottom" adds one.
fn moves(words: &[Lexeme], clause: &Clause) -> bool {
    let places = |slot: &Slot| matches!(slot, Slot::Area(_) | Slot::Quote(_) | Slot::Sticker(_));
    let area = |slot: &Slot| matches!(slot, Slot::Area(_));
    if !clause.slots.iter().any(area) || !clause.slots.iter().all(places) {
        return false;
    }
    let things = ["TEXT", "TITLE", "HOOK", "NAMETAG", "ENDCARD", "STICKER"];
    let named = clause.meanings.iter().any(|m| things.contains(&m.as_str()));
    let bare = named && (clause.meanings.iter()).all(|m| things.contains(&m.as_str()));
    let all = named && clause.meanings.contains("ALL");
    bare || clause.meanings.contains("ADD") && (all || words.windows(2).any(the_text))
}

/// A web address or the name of a page: "nasa.gov/artemis", "@veecut".
fn is_address(word: &str) -> bool {
    #[rustfmt::skip]
    const ENDS: [&str; 20] = [
        "com", "net", "org", "gov", "edu", "ph", "io", "app", "co", "me", "tv", "dev", "shop",
        "store", "ai", "gg", "ly", "info", "site", "link",
    ];
    if let Some(name) = word.strip_prefix('@') {
        return name.len() > 1;
    }
    let host = word
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let host = host.split('/').next().unwrap_or_default();
    let ends = |(name, end): (&str, &str)| !name.is_empty() && ENDS.contains(&end);
    host.starts_with("www.") || host.rsplit_once('.').is_some_and(ends)
}

/// Whether `words` begin what asks people to do something, or say where to find it: "follow me for
/// more tips", "order now", "veecut.app".
fn is_call(words: &[Lexeme]) -> bool {
    let word = |i: usize| words.get(i).map_or("", |w| w.word.as_str());
    let next = |list: &[&str]| list.contains(&word(1));
    // Buttons, sounds and stickers have such names too.
    let things = [
        "STICKER",
        "SOUND",
        "EFFECT",
        "ENDCARD",
        "PICTURE",
        "MUSIC",
        "TRANSITION",
        "FILTER",
    ];
    let named = ["button", "screen", "sticker", "sound"];
    let thing = words.iter().any(|w| named.contains(&w.word.as_str()))
        || any_meaning(words.get(1..).unwrap_or_default(), &things);
    match word(0) {
        first if is_address(first) => true,
        _ if thing => false,
        // "Like a movie", "see the difference"
        "like" => next(&["and", "&", "this", "if"]),
        "see" => next(&["you"]),
        "call" => next(&["us", "now", "me"]) || word(1).starts_with(|c: char| c.is_ascii_digit()),
        first => CALLS.contains(&first),
    }
}

/// Whether `words` give a text that is there other ones: "change the title to …", "make the title
/// say …".
fn rewrites(words: &[Lexeme]) -> bool {
    let verb = |w: &Lexeme| REWRITES.contains(&w.word.as_str()) || w.word == "make";
    let Some(at) = words.iter().position(verb) else {
        return false;
    };
    let the = |w: &Lexeme| ["the", "my", "this", "yung", "ang"].contains(&w.word.as_str());
    let says = words[at..]
        .iter()
        .any(|w| ["say", "says", "read"].contains(&w.word.as_str()));
    let says = says && words.get(at + 1).is_some_and(the);
    let quoted = words[at].word != "make" && words[at..].iter().any(|w| w.quoted);
    let line = |w: &Lexeme| ["line", "linya"].contains(&w.word.as_str());
    let named = words[at + 1..].iter().any(line) || any_meaning(&words[at + 1..], &HOLDS_TEXT[..9]);
    named && (says || quoted || rewritten(words).is_some())
}

/// Where the new words begin in "change the title to What GOLD can see". None for what only says how
/// it should be: "change the title to blue".
fn rewritten(words: &[Lexeme]) -> Option<usize> {
    let first = words
        .iter()
        .position(|w| REWRITES.contains(&w.word.as_str()))?;
    let mut i = first + 1;
    let mut thing = false;
    while i < words.len() {
        let word = words[i].word.as_str();
        if words[i].quoted {
            return None;
        }
        let rest = &words[i + 1..];
        let leads = ["to", "into", "with", "ng", "sa", "as"].contains(&word);
        if thing && leads && !rest.is_empty() && moment(rest, false).is_none() {
            return is_text(rest).then_some(i + 1);
        }
        let (found, used) = known(&words[i..]);
        thing |= ["line", "linya"].contains(&word)
            || matches!(found, Known::Meaning(m) if HOLDS_TEXT[..9].contains(&m));
        i += used;
    }
    None
}

/// Whether `words` are for the screen, and not how something there should look.
fn is_text(words: &[Lexeme]) -> bool {
    if words[0].quoted || NO_WORDS.contains(&words[0].word.as_str()) {
        return false;
    }
    if words[0].raw.starts_with(char::is_uppercase) {
        return true;
    }
    let looks = |word: &str| {
        NO_WORDS.contains(&word)
            || COLORS.iter().any(|(name, _)| *name == word)
            || word.starts_with('#')
    };
    let mut i = 0;
    while i < words.len() {
        let (found, used) = known(&words[i..]);
        if found == Known::Nothing && !looks(&words[i].word) {
            return true;
        }
        i += used;
    }
    false
}

/// Where text for the screen starts that nothing leads into. By its capital letter: "add name tag
/// Juan dela Cruz", "show my name at the bottom, Ana Reyes". After a title, a hook or what asks
/// people to do something also without one: "add a title what is gold?".
fn typed(words: &[Lexeme]) -> Option<(usize, usize, bool)> {
    if let Some(at) = rewritten(words) {
        return Some((at, 0, false));
    }
    let mut i = 0;
    // "Make the title light blue" writes nothing.
    let mut new = true;
    while i < words.len() {
        if words[i].quoted {
            return None;
        }
        let (Known::Meaning(noun), used) = known(&words[i..]) else {
            i += 1;
            continue;
        };
        // "Follow for more tips sa dulo", "put follow me at the end"
        if noun == "ENDCARD" && CALLS.contains(&words[i].word.as_str()) {
            let named = ["screen", "button"].contains(&words[i + used - 1].word.as_str());
            return (new && !named).then_some((i, 0, false));
        }
        i += used;
        new &= !["MAKE", "MOVE", "REMOVE", "TRIM", "HIDE"].contains(&noun);
        // "Add follow for more volcano facts"
        if noun == "ADD" {
            let small = |w: &&Lexeme| !w.quoted && ["a", "the", "na", "ng"].contains(&&*w.word);
            let small = words[i..].iter().take_while(small).count();
            if words.get(i + small).is_some_and(|w| !w.quoted) && is_call(&words[i + small..]) {
                return Some((i + small, 0, false));
            }
        }
        let titled = new && ["TITLE", "HOOK"].contains(&noun);
        let calls = ["ENDCARD", "ENDWITH"].contains(&noun) || new && words[i - 1].word == "ending";
        if titled || calls || ["TEXT", "NAMETAG", "STARTWITH"].contains(&noun) {
            let places = [
                "for", "is", "ay", "ni", "na", ":", ",", "at", "the", "in", "on", "sa", "screen",
                "with", "of", "ko", "as", "it", "this", "there", "here", "video", "dito",
            ];
            let capital = |w: &Lexeme| w.raw.starts_with(char::is_uppercase);
            // "Add the text For you" turns to capitals where the text begins.
            let turns = !capital(&words[i - 1]);
            let skip = words[i..]
                .iter()
                .take_while(|w| {
                    // "The end" is a title, and "at" never begins one.
                    let begins =
                        capital(w) && (turns || ["the", "of", "as"].contains(&w.word.as_str()));
                    !w.quoted
                        && !begins
                        && (places.contains(&w.word.as_str())
                            || AREAS.iter().any(|(name, _)| *name == w.word))
                })
                .count();
            let first = words.get(i + skip).filter(|w| !w.quoted)?;
            if capital(first) {
                return Some((i + skip, 0, false));
            }
            let rest = &words[i..];
            if (calls || new && noun != "NAMETAG") && is_call(&words[i + skip..]) {
                return Some((i + skip, 0, false));
            }
            let plain = titled && is_title(rest) || new && noun == "TEXT" && is_own(rest);
            return plain.then_some((i, 0, false));
        }
    }
    None
}

/// Whether the words right after "a title" are the title and not something about it.
fn is_title(words: &[Lexeme]) -> bool {
    let first = words[0].word.as_str();
    if ASKED.contains(&first) {
        return words.len() > 1;
    }
    let mut i = 0;
    let mut own = 0;
    while i < words.len() {
        let (found, used) = known(&words[i..]);
        own += usize::from(found == Known::Nothing);
        i += used;
    }
    // "2-minute recipe" is a title, and "3 seconds long" is not.
    let lasts = length(words).is_some_and(|(_, n)| {
        let next = words.get(n).map_or("", |w| w.word.as_str());
        next != "of"
            && (long(next) > 0
                || words
                    .get(n..)
                    .is_none_or(|w| w.is_empty() || known(w).0 != Known::Nothing))
    });
    let about = DESCRIBES.contains(&first) || lasts;
    words.len() > 1 && own > 0 && !about
}

/// Whether the words right after "add text" can only be that text: several, and none of them says
/// anything to VeeCut.
fn is_own(words: &[Lexeme]) -> bool {
    const PLACES: [&str; 12] = [
        "behind", "under", "over", "above", "below", "beside", "next", "near", "around", "after",
        "before", "during",
    ];
    let mut i = 0;
    let mut own = 0;
    while i < words.len() {
        match known(&words[i..]) {
            _ if words[i].quoted || PLACES.contains(&words[i].word.as_str()) => return false,
            (Known::Meaning(_), _) => return false,
            (found, used) => {
                own += usize::from(found == Known::Nothing);
                i += used;
            }
        }
    }
    own > 1 && !DESCRIBES.contains(&words[0].word.as_str())
}

/// What is left of a clause while an action takes the parts it knows.
pub(super) struct Ask<'m> {
    pub rest: BTreeSet<&'m str>,
    pub slots: Vec<Slot>,
    pub inputs: Inputs,
}

impl Ask<'_> {
    pub fn take(&mut self, meaning: &str) -> bool {
        self.rest.remove(meaning)
    }

    pub fn pull(&mut self, want: impl Fn(&Slot) -> bool) -> Option<Slot> {
        let at = self.slots.iter().position(want)?;
        Some(self.slots.remove(at))
    }

    pub fn set(&mut self, id: &str, value: String) {
        self.inputs.insert(id.to_string(), value);
    }
}

pub(super) fn kind_of(path: &std::path::Path) -> Option<AssetKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" => Some(AssetKind::Image),
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "aiff" => Some(AssetKind::Audio),
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "mts" | "mpg" => Some(AssetKind::Video),
        _ => None,
    }
}

/// "30 seconds long"
fn long(word: &str) -> usize {
    usize::from(["long", "lang", "max", "or"].contains(&word))
}

fn number(word: &str) -> Option<f64> {
    word.parse()
        .ok()
        .filter(|_| word.starts_with(|c: char| c.is_ascii_digit()))
        .or_else(|| NUMBERS.iter().find(|(name, _)| *name == word).map(|n| n.1))
}

fn unit(word: &str) -> Option<f64> {
    match word {
        "s" | "sec" | "secs" | "second" | "seconds" | "segundo" | "segundos" => Some(1.0),
        "m" | "min" | "mins" | "minute" | "minutes" | "minuto" | "minutos" => Some(60.0),
        _ => None,
    }
}

/// A length with its unit: "30 seconds", "30s", "half a minute", "1 minute and 30 seconds".
fn length(words: &[Lexeme]) -> Option<(f64, usize)> {
    let word = |i: usize| {
        words
            .get(i)
            .filter(|w| !w.quoted)
            .map_or("", |w| w.word.as_str())
    };
    let split = word(0)
        .find(|c: char| c.is_ascii_alphabetic())
        .filter(|&i| i > 0)
        .map(|i| word(0).split_at(i));
    let (mut total, mut n) = if let Some((digits, letters)) = split {
        (number(digits)? * unit(letters)?, 1)
    } else if word(0) == "half" && ["a", "ng"].contains(&word(1)) {
        (0.5 * unit(word(2))?, 3)
    } else {
        (number(word(0))? * unit(word(1))?, 2)
    };
    let more = n + usize::from(["and", "at"].contains(&word(n)));
    if total >= 60.0
        && let Some((rest, m)) = length(&words[more.min(words.len())..])
        && rest < 60.0
    {
        total += rest;
        n = more + m;
    }
    Some((total, n))
}

/// A moment: "0:05", "5 seconds", "5s", or a bare "5" where one is expected. True when it is
/// clearly a time.
fn moment(words: &[Lexeme], bare: bool) -> Option<(f64, bool, usize)> {
    let word = words.first().filter(|w| !w.quoted)?.word.as_str();
    if word.contains(':') {
        return super::parse_seconds(word).map(|t| (t, true, 1));
    }
    if let Some((d, n)) = length(words) {
        return Some((d, true, n));
    }
    let digits = word.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    (bare && digits)
        .then(|| super::parse_seconds(word))
        .flatten()
        .map(|t| (t, false, 1))
}

/// A part of something: "20%", "20 percent", "0.056", and "half" as in "slower by half".
fn share(words: &[Lexeme]) -> Option<(f64, usize)> {
    let word = |i: usize| {
        words
            .get(i)
            .filter(|w| !w.quoted)
            .map_or("", |w| w.word.as_str())
    };
    if word(0).starts_with("0.")
        && let Ok(part) = word(0).parse::<f64>()
        && unit(word(1)).is_none()
        && word(1) != "x"
    {
        return Some((part, 1));
    }
    let (digits, n) = match word(0).strip_suffix('%') {
        Some(digits) => (digits, 1),
        None if ["percent", "pct", "porsyento"].contains(&word(1)) => (word(0), 2),
        None => return ["half", "kalahati"].contains(&word(0)).then_some((0.5, 1)),
    };
    Some((digits.parse::<f64>().ok()? / 100.0, n))
}

/// [`share`] by which something changes. "20% speed" is what it is to be.
fn part(words: &[Lexeme]) -> Option<(f64, usize)> {
    let speed = |w: &Lexeme| ["speed", "bilis"].contains(&w.word.as_str());
    share(words).filter(|(_, n)| !words.get(*n).is_some_and(speed))
}

/// A speed: "2x", "x2", "half speed", "twice as fast", "50%".
fn times(words: &[Lexeme]) -> Option<(f64, usize)> {
    let word = |i: usize| {
        words
            .get(i)
            .filter(|w| !w.quoted)
            .map_or("", |w| w.word.as_str())
    };
    let speed = |i: usize| usize::from(["speed", "bilis"].contains(&word(i)));
    if let Some(x) = word(0)
        .strip_suffix(['x', '×'])
        .or_else(|| word(0).strip_prefix(['x', '×']))
        .and_then(|digits| digits.parse::<f64>().ok())
    {
        return Some((x, 1 + speed(1)));
    }
    if word(0) != "half"
        && let Some((p, n)) = share(words)
    {
        return Some((p, n + speed(n)));
    }
    if word(1) == "x"
        && let Some(x) = number(word(0))
    {
        return Some((x, 2 + speed(2)));
    }
    match (word(0), word(1)) {
        ("half", "speed") => Some((0.5, 2)),
        ("half", "the") if word(2) == "speed" => Some((0.5, 3)),
        ("double", "speed") => Some((2.0, 2)),
        ("double", "the") if word(2) == "speed" => Some((2.0, 3)),
        ("quarter", "speed") => Some((0.25, 2)),
        ("twice", "as") if word(2) == "fast" => Some((2.0, 3)),
        ("twice", "the") if word(2) == "speed" => Some((2.0, 3)),
        ("triple", "speed") => Some((3.0, 2)),
        _ => None,
    }
}

/// Whether `text` is shown in the captions or titles of the edit, as words or as the parts of one
/// with hyphens: "Littra" in "Taurus-Littra".
fn shown(scene: &Scene, text: &str) -> bool {
    let split = |text: &str| -> Vec<String> {
        let parts = text.split(|c: char| c.is_whitespace() || ['-', '–', '/'].contains(&c));
        let letters = |part: &str| -> String {
            let letters = part.chars().filter(|c| c.is_alphanumeric());
            letters.flat_map(char::to_lowercase).collect()
        };
        let parts = parts.map(letters);
        parts.filter(|part| !part.is_empty()).collect()
    };
    let wanted = split(text);
    let holds = |words: &[String]| words.windows(wanted.len()).any(|part| part == wanted);
    if wanted.is_empty() {
        return false;
    }
    let pages = captions::current(scene.project).iter();
    let captions: Vec<String> = pages
        .filter_map(|item: &Item| match &item.body {
            ItemBody::Caption(page) => Some(page.words.iter().flat_map(|w| split(&w.text))),
            _ => None,
        })
        .flatten()
        .collect();
    let mut items = scene.project.tracks.iter().flat_map(|track| &track.items);
    holds(&captions)
        || items.any(|item| matches!(&item.body, ItemBody::Text(text) if holds(&split(&text.text))))
}
