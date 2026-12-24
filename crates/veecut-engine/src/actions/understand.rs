//! What typed words mean, in English and Taglish, without a model. Strict on purpose: every word
//! of a request must be accounted for, or the whole request goes back to the caller for an agent.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use anyhow::{Result, bail};

use super::said::Said;
use super::words::*;
use super::{
    Action, InputKind, Inputs, Match, Scene, all, asks, clock, find, picture, quote, seconds,
};
use crate::captions;
use crate::project::{AssetKind, Canvas, Color, FilterLook, Item, ItemBody, Project, TrackKind};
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
}

/// One word of a request: as typed, and lowercase without punctuation around it.
#[derive(Clone, Debug)]
pub(super) struct Lexeme {
    pub raw: String,
    pub word: String,
    pub quoted: bool,
    /// What was typed right behind it when that says something: `-` as in "i-cut", or `?`.
    pub tail: Option<char>,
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
static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    all()
        .iter()
        .map(|action| {
            let ways = action
                .words
                .iter()
                .map(|way| {
                    let lexemes = lex(way);
                    let mut meanings = BTreeSet::new();
                    let mut i = 0;
                    while i < lexemes.len() {
                        let (meaning, used) = meaning(&lexemes[i..]);
                        meanings.extend(meaning);
                        i += used;
                    }
                    meanings
                })
                .collect();
            (action, ways)
        })
        .collect()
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

/// People speak of who is on screen as I, she, he or they.
fn first_person(word: &str) -> &str {
    match word {
        "he" | "she" | "they" | "we" => "i",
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

fn lex(text: &str) -> Vec<Lexeme> {
    let text = text
        .replace(['“', '”', '„', '«', '»'], "\"")
        .replace(['’', '‘'], "'");
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let c = rest.chars().next().expect("not empty");
        if c.is_whitespace() {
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
            let inside = rest[1..end].trim().to_string();
            out.push(Lexeme {
                raw: inside.clone(),
                word: String::new(),
                quoted: true,
                tail: None,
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
    out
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

fn push_word(out: &mut Vec<Lexeme>, raw: &str) {
    // "music ?"
    if raw.contains('?') && raw.trim_matches(['?', '!']).is_empty() {
        if let Some(last) = out.last_mut() {
            last.tail = Some('?');
        }
        return;
    }
    let mut push = |raw: &str, word: String, tail: Option<char>| {
        out.push(Lexeme {
            raw: raw.to_string(),
            word,
            quoted: false,
            tail,
        });
    };
    let outside = |c: char| ",;.!?()[]…".contains(c);
    let asked = raw.ends_with(['?', '!']) && raw.contains('?');
    let asked = asked.then_some('?');
    let body = raw.trim_matches(outside);
    let body = body.strip_suffix(':').unwrap_or(body);
    // An emoji alone says nothing.
    let body = if body.is_ascii() || body.contains(char::is_alphanumeric) {
        body
    } else {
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
            let mut parts = body.split(['-', '–', '/']).peekable();
            let mut first = true;
            while let Some(part) = parts.next() {
                if !std::mem::take(&mut first) && ranged {
                    push("-", "-".into(), None);
                }
                if !part.is_empty() {
                    let tail = parts.peek().map_or(asked, |_| Some('-'));
                    push(part, part.to_lowercase(), tail);
                }
            }
        } else {
            push(body, lower, asked);
        }
    }
    let tail = &raw[raw.trim_end_matches(outside).len()..];
    if raw.trim_matches(outside).ends_with(':') {
        push(":", ":".into(), None);
    }
    if tail.contains([',', ';', '.', '!', '?', '…']) && !body.is_empty() {
        push(",", ",".into(), None);
    }
}

/// What the words at the start of a request are.
#[derive(Clone, Copy, PartialEq)]
enum Known {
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

fn known(words: &[Lexeme]) -> (Known, usize) {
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
fn corrected(mut lexemes: Vec<Lexeme>, known: impl Fn(&str) -> bool) -> Vec<Lexeme> {
    for lexeme in lexemes.iter_mut().filter(|l| !l.quoted) {
        if !known(&lexeme.word)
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
                let wrong = used > 1
                    && COMPLAINS.contains(&here)
                    && (here != "looks" || ["BRIGHT", "VIVID"].contains(&meaning));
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

pub(super) struct Reader<'a> {
    pub scene: &'a Scene<'a>,
    /// Inputs given beside the words.
    given: &'a Inputs,
    said: OnceCell<Option<Said>>,
    styles: OnceCell<Vec<(String, String)>>,
    files: OnceCell<Vec<(String, String, AssetKind)>>,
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
    let (said, words): (&[&str], _) = match action.id {
        "caption_size" => (&["size"], one("size", "captions")?),
        "caption_style" => (&["style"], one("style", "captions")?),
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
    fn new(scene: &'a Scene<'a>, given: &'a Inputs) -> Self {
        Reader {
            scene,
            given,
            said: OnceCell::new(),
            styles: OnceCell::new(),
            files: OnceCell::new(),
        }
    }

    fn text(&self, text: &str) -> Vec<Match> {
        let lexemes = lex(text);
        let mut words = lexemes.iter().map(|l| l.word.as_str());
        let first = words.find(|word| !OPENERS.contains(word));
        if lexemes.len() > 60 || first.is_none_or(|word| QUESTIONS.contains(&word)) {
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
                || about_stickers && stickers::find(word).is_some()
        });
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

/// The actions whose wording is closest to `text`, best first, for when nothing was understood.
pub fn nearest(text: &str, scene: &Scene, limit: usize) -> Vec<&'static Action> {
    let lexemes = corrected(lex(text), |_| false);
    let mut asked = BTreeSet::new();
    let mut i = 0;
    while i < lexemes.len() {
        let (meaning, used) = meaning(&lexemes[i..]);
        asked.extend(meaning);
        i += used;
    }
    let generic = ["REMOVE", "ADD", "MAKE", "USE"];
    let mut scored: Vec<(f64, &'static Action)> = PATTERNS
        .iter()
        .map(|(action, ways)| {
            let score = ways
                .iter()
                .map(|way| {
                    let weigh = |words: &mut dyn Iterator<Item = &String>| {
                        words
                            .map(|w| {
                                if generic.contains(&w.as_str()) {
                                    0.2
                                } else {
                                    1.0
                                }
                            })
                            .sum::<f64>()
                    };
                    let shared = weigh(&mut way.intersection(&asked));
                    shared / weigh(&mut way.union(&asked)).max(0.1)
                })
                .fold(0.0, f64::max);
            (score, *action)
        })
        .filter(|(score, _)| *score > 0.1)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<&'static Action> = scored.into_iter().map(|s| s.1).take(limit).collect();
    for next in super::suggest(scene, limit) {
        if out.len() < limit
            && let Some(action) = find(next.action)
            && !out.iter().any(|a| a.id == action.id)
        {
            out.push(action);
        }
    }
    out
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
            !part.iter().any(|l| l.quoted) && told && !has(WISHES) && !has(&NO_STORY)
        };
        let (mut kept, mut told) = (Vec::new(), Vec::new());
        for part in parts() {
            if tells(part) {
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
                    .all(|s| matches!(s, Slot::Here | Slot::This(_)))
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
            // "at 0:05" is a time; the Tagalog "at" joins two requests.
            let joins = i >= within
                && !lexeme.quoted
                && JOINS.contains(&lexeme.word.as_str())
                && (lexeme.word != "at"
                    || lexemes.get(i + 1).is_some_and(|next| {
                        !next.word.starts_with(|c: char| c.is_ascii_digit()) && next.word != "the"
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
        if parts.is_empty() || parts.len() > 10 {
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
        // "Take the filter off, back to how it was" does not throw the whole edit away.
        if found.iter().skip(1).any(|m| m.action == "start_over") {
            return Vec::new();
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
        let mut best: Vec<Option<Vec<Match>>> = vec![None; n + 1];
        let mut verbs: Vec<Option<&'static str>> = vec![None; n + 1];
        best[0] = Some(Vec::new());
        for end in 1..=n {
            for start in 0..end {
                let Some(before) = best[start].clone() else {
                    continue;
                };
                let whole = &lexemes[parts[start].start..parts[end - 1].end];
                let comma = start > 0
                    && lexemes[parts[start - 1].end..parts[start].start]
                        .iter()
                        .all(|l| l.word == ",");
                // "add captions and make them bigger" is still about the captions.
                let topic = before.last().is_some_and(|m| {
                    ["add_captions", "caption_style", "caption_size"].contains(&m.action)
                }) && (loose
                    || whole.iter().any(|w| PRONOUNS.contains(&w.word.as_str())));
                let Some((found, verb)) = self.request(whole, verbs[start], topic, comma) else {
                    continue;
                };
                let mut all = before;
                all.extend(found);
                if best[end].as_ref().is_none_or(|b| b.len() < all.len()) {
                    best[end] = Some(all);
                    verbs[end] = verb.or(verbs[start]);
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
        captions: bool,
        comma: bool,
    ) -> Option<(Vec<Match>, Option<&'static str>)> {
        if let Some(fix) = self.respelled(words) {
            return Some((vec![fix], None));
        }
        let found = self.matches(words, verb, captions, comma)?;
        let wanted = match mood(words, verb.is_some()) {
            Mood::Asks => true,
            Mood::Wonders => found.0.iter().all(|m| m.action == "check_video"),
            Mood::Tells => false,
        };
        wanted.then_some(found)
    }

    /// The actions with a place for all the words of one request, whatever its mood.
    fn matches(
        &self,
        words: &[Lexeme],
        verb: Option<&'static str>,
        captions: bool,
        comma: bool,
    ) -> Option<(Vec<Match>, Option<&'static str>)> {
        let clause = self.read(words)?;
        let own = VERBS
            .into_iter()
            .find(|verb| clause.meanings.contains(*verb));
        let mut alone = self.fit(&clause);
        if alone.is_none() && captions {
            let mut more = clause.clone();
            more.meanings.insert("CAPTION".into());
            alone = self
                .fit(&more)
                .filter(|found| found[0].action.starts_with("caption_"));
        }
        let Some(verb) = verb.filter(|_| own.is_none()) else {
            return alone.map(|found| (found, own));
        };
        let away = AWAY.contains(&verb);
        // "Trim the silences and the music" does not add any.
        let bare = clause.slots.is_empty() && clause.meanings.len() == 1;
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

    fn read(&self, words: &[Lexeme]) -> Option<Clause> {
        let mut clause = Clause::default();
        let sticker = named_sticker(words);
        let words = match &sticker {
            Some((name, rest)) => {
                clause.slots.push(Slot::Sticker(name));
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
        if let Some(found) = self.lead_in(words, &mut clause)? {
            self.collect(&found, &mut clause)?;
        } else {
            self.collect(words, &mut clause)?;
        }
        Some(clause)
    }

    /// Text that follows words such as "where I say" or "that says" is taken as typed, up to a
    /// time or a place at its end. Returns the words around it.
    fn lead_in(&self, words: &[Lexeme], clause: &mut Clause) -> Option<Option<Vec<Lexeme>>> {
        let lower: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
        let spoken_by_me: Vec<&str> = lower
            .iter()
            .map(|word| match first_person(word) {
                "says" => "say",
                "mentions" => "mention",
                word => word,
            })
            .collect();
        let mut best: Option<(usize, usize, bool)> = None;
        for (leads, spoken) in [(SPOKEN, true), (WRITTEN, false)] {
            for lead in leads {
                let lead: Vec<&str> = lead.split(' ').collect();
                let words_said = if spoken { &spoken_by_me } else { &lower };
                if let Some(at) = words_said.windows(lead.len()).position(|w| w == lead.as_slice())
                    && at + lead.len() < words.len()
                    // "As I say them" and "the line I said twice" quote nothing.
                    && !["them", "it", "i"].contains(&words_said[at + lead.len()])
                    && best.is_none_or(|(b, n, _)| at < b || at == b && lead.len() > n)
                {
                    best = Some((at, lead.len(), spoken));
                }
            }
        }
        let Some((at, len, spoken)) = best.or_else(|| typed(words)) else {
            return Some(None);
        };
        if spoken && points(&words[..at], &["to", "from", "at", "sa"]) {
            clause.meanings.insert("TO".into());
        }
        let rest = &words[at + len..];
        let (text, tail) = if rest[0].quoted {
            (rest[0].raw.clone(), 1)
        } else {
            // The longest ending that is only times, places and sizes is not part of the text.
            let end = (1..rest.len())
                .find(|&k| {
                    let mut tail = Clause::default();
                    (!FILLING.contains(&rest[k].word.as_str())
                        || self.time(&rest[k..]).is_some()
                        || self.value(&rest[k..]).is_some())
                        && self.collect(&rest[k..], &mut tail).is_some()
                        && !tail.slots.is_empty()
                        && tail.meanings.iter().all(|m| {
                            ["ALL", "ONLYFIRST", "ONLYLAST", "ATEND", "ATSTART"]
                                .contains(&m.as_str())
                        })
                        && !tail
                            .slots
                            .iter()
                            .any(|s| matches!(s, Slot::Color(_) | Slot::Quote(_) | Slot::File(..)))
                })
                .unwrap_or(rest.len());
            let text: Vec<&str> = rest[..end].iter().map(|w| w.raw.as_str()).collect();
            (text.join(" ").replace(" ,", ","), end)
        };
        // 'Say "Welcome"' is read out loud. Without the quotes it may be a wish: "say it better".
        if !spoken
            && rest[0].quoted
            && lower[at..at + len] == ["say"]
            && lower[..at].iter().all(|word| FILLING.contains(word))
        {
            clause.meanings.insert("READ".into());
        }
        let text = text.trim().trim_end_matches(',').to_string();
        if text.is_empty() || !rest[0].quoted && !spoken && goes_on(rest) {
            return None;
        }
        if spoken {
            // Only what is really said in the video counts, unless it was quoted.
            if !rest[0].quoted && !self.says(&text) {
                // "Make the words pop" is no quote either.
                return lower[at + len - 1].starts_with("word").then_some(None);
            }
            clause.slots.push(Slot::Spoken(text));
        } else {
            clause.slots.push(Slot::Written(text));
        }
        Some(Some(
            words[..at].iter().chain(&rest[tail..]).cloned().collect(),
        ))
    }

    pub fn has_shape(&self, slot: &Slot) -> bool {
        let canvas = &self.scene.project.canvas;
        matches!(slot, Slot::Shape(shape) if Canvas::from_aspect(shape)
            .is_some_and(|c| (c.width, c.height) == (canvas.width, canvas.height)))
    }

    pub fn said(&self) -> Option<&Said> {
        self.said.get_or_init(|| self.scene.said()).as_ref()
    }

    fn says(&self, phrase: &str) -> bool {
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
                if points(&words[..i], &["to", "from", "at", "sa"]) {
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
            // The nineties, not ninety seconds.
            let decade = here[0].word == "90s" && meaning(here).1 > 1;
            let time = (!decade).then(|| self.time(here)).flatten();
            if let Some((slot, used)) = time.or_else(|| self.value(here)) {
                clause.slots.push(slot);
                i += used;
                continue;
            }
            let (meaning, used) = meaning(here);
            let word = here[0].word.as_str();
            if used == 1 && REFUSED.contains(&word) {
                return None;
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
                let thing = added || ["PAUSE", "RETAKE", "FILLER"].contains(&meaning.as_str());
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
                            | "RETAKE"
                            | "FILLER"
                            | "TRANSITION"
                            | "EFFECT"
                            | "FILTER",
                    ))
                );
            let whole = ["video", "vid", "edit", "reel"].contains(&next(1))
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
        // "from 0:05 to 0:10", "between 5 and 10 seconds", "0:05-0:10"
        let lead = usize::from(["from", "between", "mula", "sa"].contains(&word(0)));
        // "seconds 10 to 16"
        let named = usize::from(["second", "seconds"].contains(&word(lead)));
        let lead = lead + named;
        // A bare "5" starts a range when its end is clearly a time: "5 to 10 seconds".
        let ranged = lead > 0
            || ["to", "-", "hanggang"].contains(&word(1))
                && moment(words.get(2..).unwrap_or_default(), false).is_some();
        if let Some((a, _, n)) = moment(&words[lead..], ranged) {
            let mid = lead + n;
            if ["to", "and", "until", "-", "till", "hanggang", "at"].contains(&word(mid))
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
                if let Some((d, n)) = length(&words[1..]) {
                    return Some((Slot::For(d), 1 + n));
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

    fn styles(&self) -> &[(String, String)] {
        self.styles.get_or_init(|| {
            picture::styles(self.scene.ws)
                .into_iter()
                .map(|(id, short)| (id, short.to_lowercase()))
                .collect()
        })
    }

    /// Lowercase names of the files a request may mean, with and without their extension.
    fn files(&self) -> &[(String, String, AssetKind)] {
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
        let meanings: BTreeSet<&str> = clause.meanings.iter().map(String::as_str).collect();
        if meanings.contains("PUNCHY") {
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

    fn matched(&self, id: &'static str, inputs: Inputs) -> Match {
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
        let clip = action.id == "mute" && meanings.contains("clip");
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
                .filter(|slot| !matches!(slot, Slot::This(_)))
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
        if let Some(answer) = asks::inputs(self, action.id, &mut ask, this) {
            return answer;
        }
        let time = |t: f64| ((t * 1000.0).round() / 1000.0).to_string();
        let project = self.scene.project;
        // "The text" is the captions, unless other words are on screen or are being written.
        let means = match action.id {
            "caption_style" | "caption_size" if only_captions(project) => Some("CAPTION"),
            "add_title" => Some("TITLE"),
            _ => None,
        };
        if let Some(means) = means
            && ask.take("TEXT")
        {
            ask.rest.insert(means);
        }
        match action.id {
            "cut_pauses" => {
                ask.take("ALL");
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
                ask.take("BIT");
                ask.take("VERSION");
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
                    None => {}
                }
            }
            "slow_motion" | "speed_up" => {
                let slow = action.id == "slow_motion";
                let slower = ask.rest.contains("SLOW");
                let changes = slower || ask.rest.contains("FAST");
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
                // Without a place it would mean the whole video, which this does not do.
                if !scoped {
                    return None;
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
                ask.take("SIZE");
                ask.take("BIT");
                ask.take("MORE");
                if ask.rest.contains("BIG") {
                    ask.set("size", "bigger".into());
                } else if ask.take("SMALL") {
                    ask.set("size", "smaller".into());
                    ask.rest.insert("BIG");
                }
            }
            // Read before anything else, by `respelled`.
            "fix_word" => return None,
            "add_hook" => {
                ask.take("ATSTART");
                let text = ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_)));
                if let Some(Slot::Quote(text) | Slot::Written(text)) = text {
                    ask.set("text", text);
                }
            }
            "add_title" => {
                let text = ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_)))?;
                if let Slot::Quote(text) | Slot::Written(text) = text {
                    ask.set("text", text);
                }
                if ask.take("ATSTART") {
                    ask.set("at", "0".into());
                }
                // Where titles go anyway.
                ask.pull(|s| *s == Slot::Area("top"));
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
                ask.pull(|s| *s == Slot::Area("bottom"));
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
                    ask.set("role", role.trim().to_string());
                }
                if let Some(Slot::At(t)) = ask.pull(|s| matches!(s, Slot::At(_))) {
                    ask.set("at", time(t));
                }
            }
            "end_card" => {
                let ends = ask.take("ATEND");
                let text = ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_)));
                if let Some(Slot::Quote(text) | Slot::Written(text)) = text {
                    ask.set("text", text);
                    if ends {
                        ask.take("TITLE");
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
                ask.take("DUCK");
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
                    // "Add a beat" is music too.
                    let beds = [
                        ("PADS", "pads"),
                        ("PLUCKS", "plucks"),
                        ("LIGHTBEAT", "beat"),
                        ("BEAT", "beat"),
                        ("CALM", "pads"),
                        ("ARCADE", "arcade"),
                    ];
                    let bed = beds.into_iter().find(|(word, _)| ask.take(word));
                    if let Some((word, bed)) = bed {
                        ask.set("bed", bed.into());
                        if word != "CALM" {
                            ask.rest.insert("MUSIC");
                        }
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
                match side {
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
                    // Footage nobody has yet has to be found first.
                    None if picture::unused(project).is_empty() => return None,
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
                    Some(Slot::At(t)) => {
                        let lasts = match ask.pull(|s| matches!(s, Slot::For(_))) {
                            Some(Slot::For(d)) => d,
                            _ => return None,
                        };
                        ask.set("from", time(t));
                        ask.set("to", time(t + lasts));
                    }
                    _ => {}
                }
            }
            "blur_background" | "remove_background" => {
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
                ask.take("BIT");
                ask.take("MORE");
                // "Zoom in on me" alone is one zoom at one moment.
                if ask.take("TALKING") {
                    ask.take("ONFACE");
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

    /// "change “Cold” to “GOLD”", "it says “Cold” but I said “GOLD”", "it's “GOLD”, not “Cold”".
    fn respelled_quotes(&self, words: &[Lexeme]) -> Option<Match> {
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
        ];
        const TURNED: &[&str] = &["not", "hindi", "instead"];
        let quotes: Vec<usize> = (0..words.len()).filter(|&i| words[i].quoted).collect();
        let &[first, second] = quotes.as_slice() else {
            return None;
        };
        let around = || words.iter().filter(|w| !w.quoted).map(|w| w.word.as_str());
        if !around().all(|w| ABOUT.contains(&w) || FILLING.contains(&w))
            || !around().any(|w| ABOUT.contains(&w))
        {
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
            "fix_word",
            Inputs::from([
                ("wrong".into(), words[wrong].raw.clone()),
                ("right".into(), words[right].raw.clone()),
            ]),
        ))
    }

    /// "change Cold to GOLD", "Cold should be GOLD", "it's GOLD, not Cold", without quotes: only
    /// when the captions or titles show the wrong word, and it is no word for something else here.
    fn respelled(&self, words: &[Lexeme]) -> Option<Match> {
        if words.iter().any(|w| w.quoted) {
            return self.respelled_quotes(words);
        }
        let mut words = words;
        while let Some(last) = words.last() {
            let trailing = [
                "everywhere",
                "please",
                "captions",
                "caption",
                "in",
                "the",
                "sa",
                "lahat",
                ",",
                "ng",
                "po",
                "pls",
            ];
            if !trailing.contains(&last.word.as_str()) {
                break;
            }
            words = &words[..words.len() - 1];
        }
        let lower: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
        let find = |wanted: &[&str], from: usize| {
            lower
                .iter()
                .enumerate()
                .skip(from)
                .find(|(_, w)| wanted.contains(w))
                .map(|(i, _)| i)
        };
        let start = lower
            .iter()
            .take_while(|w| {
                ["please", "pls", "paki", "can", "you", "could", "and", ","].contains(w)
            })
            .count();
        let (wrong, right) = if ["change", "replace", "fix", "correct", "palitan", "itama"]
            .contains(lower.get(start)?)
        {
            let skip = lower[start + 1..]
                .iter()
                .take_while(|w| ["the", "word", "words", "yung", "ang", "salitang"].contains(w))
                .count();
            let from = start + 1 + skip;
            let to = find(&["to", "with", "into", "by", "ng", "sa"], from + 1)?;
            (from..to, to + 1..words.len())
        } else if lower.get(start..start + 2) == Some(&["it", "says"])
            && let Some(but) = find(&["but", "instead"], start + 3)
        {
            // "It says Cold but it's GOLD", "it says Cold instead of GOLD"
            let skip = lower[but + 1..]
                .iter()
                .take_while(|w| {
                    [
                        "it", "it's", "its", "is", "should", "be", "spelled", "of", "i", "said",
                    ]
                    .contains(w)
                })
                .count();
            (start + 2..but, but + 1 + skip..words.len())
        } else if let Some(from) = ["it's", "its", "it should be", "it should say"]
            .into_iter()
            .map(|lead| lead.split(' ').collect::<Vec<_>>())
            .find(|lead| lower[start..].starts_with(lead))
            .map(|lead| start + lead.len())
            && let Some(not) = find(&["not"], from)
        {
            let end = if lower.get(not - 1) == Some(&",") {
                not - 1
            } else {
                not
            };
            (not + 1..words.len(), from..end)
        } else {
            let mid = lower.windows(2).position(|w| w == ["should", "be"])?;
            (start..mid, mid + 2..words.len())
        };
        if wrong.is_empty() || wrong.len() > 3 || right.is_empty() || right.len() > 4 {
            return None;
        }
        // "change the music to …" is about the music, however often the word is said.
        let about = |range: &std::ops::Range<usize>| {
            let stems: Vec<String> = words[range.clone()].iter().map(|w| stem(&w.word)).collect();
            (1..=stems.len()).any(|n| stems.windows(n).any(|w| DICTIONARY.forms.contains_key(w)))
        };
        let text = |range: std::ops::Range<usize>| {
            words[range]
                .iter()
                .map(|w| w.raw.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let small = words[wrong.clone()]
            .iter()
            .all(|w| FILLING.contains(&w.word.as_str()) && w.word != "veecut");
        if small || about(&wrong) || !shown(self.scene, &text(wrong.clone())) {
            return None;
        }
        Some(self.matched(
            "fix_word",
            Inputs::from([("wrong".into(), text(wrong)), ("right".into(), text(right))]),
        ))
    }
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

/// Whether the captions are the only words on screen.
fn only_captions(project: &Project) -> bool {
    super::captions::shown(project)
        && !project.tracks.iter().any(|track| {
            track.kind != TrackKind::Captions
                && track
                    .items
                    .iter()
                    .any(|item| matches!(item.body, ItemBody::Text(_)))
        })
}

/// Whether another request follows in the same breath: "… that says Demo tapos lagyan ng music".
fn goes_on(words: &[Lexeme]) -> bool {
    words.iter().enumerate().any(|(i, w)| {
        JOINS.contains(&w.word.as_str()) && w.word != "," && {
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

/// Where text for the screen starts that nothing leads into, by its capital letter: "add name tag
/// Juan dela Cruz", "show my name at the bottom, Ana Reyes".
fn typed(words: &[Lexeme]) -> Option<(usize, usize, bool)> {
    let mut i = 0;
    while i < words.len() {
        if words[i].quoted {
            return None;
        }
        let (known, used) = meaning(&words[i..]);
        i += used;
        if known.is_some_and(|m| ["TITLE", "TEXT", "NAMETAG", "HOOK"].contains(&m.as_str())) {
            let places = [
                "for", "is", "ay", "ni", "na", ":", ",", "at", "the", "in", "on", "sa", "screen",
                "with", "of", "ko", "as",
            ];
            let skip = words[i..]
                .iter()
                .take_while(|w| {
                    !w.quoted
                        && (places.contains(&w.word.as_str())
                            || AREAS.iter().any(|(name, _)| *name == w.word))
                })
                .count();
            let first = words.get(i + skip)?;
            let capital = !first.quoted && first.raw.starts_with(char::is_uppercase);
            return capital.then_some((i + skip, 0, false));
        }
    }
    None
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

fn kind_of(path: &std::path::Path) -> Option<AssetKind> {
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

/// A part of something: "20%", "20 percent", and "half" as in "slower by half".
fn share(words: &[Lexeme]) -> Option<(f64, usize)> {
    let word = |i: usize| {
        words
            .get(i)
            .filter(|w| !w.quoted)
            .map_or("", |w| w.word.as_str())
    };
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

/// Whether `text` is shown in the captions or titles of the edit.
fn shown(scene: &Scene, text: &str) -> bool {
    let letters = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let wanted = letters(text);
    let words: Vec<String> = captions::current(scene.project)
        .iter()
        .filter_map(|item: &Item| match &item.body {
            ItemBody::Caption(page) => Some(page.words.iter().map(|w| letters(&w.text))),
            _ => None,
        })
        .flatten()
        .collect();
    let n = text.split_whitespace().count().max(1);
    !wanted.is_empty() && words.windows(n).any(|w| w.concat() == wanted)
}
