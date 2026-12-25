//! What the lines of a talk are to somebody who hears them for the first time: which make sense
//! alone, which answer or only react, where something new begins, and what is told twice.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use std::sync::LazyLock;

use regex::Regex;

use super::apart::{apart, opens, written};
use super::clean_token;
use crate::transcript::{Sentence, Transcript};

const END: [char; 4] = ['.', '?', '!', '…'];

/// A word that opens a line and leans on what was said before it: it goes on with that, or points
/// at it.
const LEANS: &[&str] = &[
    "and",
    "but",
    "because",
    "or",
    "nor",
    "also",
    "then",
    "which",
    "who",
    "whose",
    "yet",
    "plus",
    "although",
    "though",
    "whereas",
    "however",
    "instead",
    "therefore",
    "otherwise",
    "anyway",
    "except",
    "unless",
    "it",
    "its",
    "it's",
    "they",
    "they're",
    "they've",
    "their",
    "he",
    "he's",
    "she",
    "she's",
    "his",
    "her",
    "him",
    "them",
    "that",
    "that's",
    "this",
    "those",
    "these",
    "pero",
    "kasi",
    "dahil",
    "kaya",
    "tapos",
    "saka",
    "tsaka",
    "sila",
    "siya",
    "nila",
    "niya",
    "ito",
    "iyon",
    "iyan",
    "yun",
    "yan",
    "'yun",
    "'yan",
    "ganun",
    "ganoon",
];
/// These lean in Tagalog only: "At our plant in Utah" begins something in English.
const LEANS_IN_TAGALOG: &[&str] = &["at", "o"];
const TAGALOG: &[&str] = &[
    "ang", "ng", "mga", "sa", "ay", "na", "yung", "ko", "mo", "namin", "natin", "pa", "lang",
    "din", "rin", "naman", "ba", "po", "ako", "ka", "wala", "walang", "ni",
];
/// Who or what a Tagalog line is about, or that it asks. "Pilipino pa lang" has none of these.
const TAGALOG_ABOUT: &[&str] = &[
    "ang", "ay", "si", "sina", "ako", "ikaw", "ka", "tayo", "kami", "kayo", "ko", "mo", "natin",
    "namin", "may", "yung", "mga", "paano", "bakit", "ano", "sino", "kailan", "saan",
];
/// It speaks of somebody or something from before, further in too.
const TAGALOG_POINTS: &[&str] = &[
    "nito", "niyan", "niyon", "noon", "nila", "niya", "sila", "siya",
];
/// Nothing is lost when a line starts after these.
const MILD: &[&[&str]] = &[
    &["you", "know"],
    &["i", "mean"],
    &["of", "course"],
    &["all", "right"],
    &["so"],
    &["well"],
    &["now"],
    &["okay"],
    &["ok"],
    &["oh"],
    &["alright"],
    &["look"],
    &["like"],
    &["um"],
    &["uh"],
    &["ah"],
    &["hmm"],
    &["ayun"],
    &["kumbaga"],
    &["ibig", "sabihin"],
];
/// Those of them that go on with what was just said: they explain it, or give in to it.
const EXPLAINS: &[&[&str]] = &[
    &["i", "mean"],
    &["of", "course"],
    &["like"],
    &["ayun"],
    &["kumbaga"],
    &["ibig", "sabihin"],
];
/// Said with a comma after it, it answers somebody.
const REPLIES: &[&str] = &[
    "yes",
    "yeah",
    "yep",
    "no",
    "nope",
    "right",
    "exactly",
    "absolutely",
    "sure",
    "oo",
    "opo",
    "hindi",
];
/// "Yeah, absolutely." "They did." "It is, and heart." Nobody misses these.
const REACTS: &[&str] = &[
    "yeah",
    "yes",
    "no",
    "right",
    "exactly",
    "absolutely",
    "okay",
    "ok",
    "sure",
    "wow",
    "they",
    "did",
    "it",
    "is",
    "was",
    "and",
    "that's",
    "great",
    "awesome",
    "cool",
    "pretty",
    "very",
    "of",
    "course",
    "oh",
    "thank",
    "thanks",
    "you",
    "true",
    "totally",
    "definitely",
    "correct",
    "mhm",
    "oo",
    "opo",
    "tama",
    "sige",
    "talaga",
];
/// Somebody else answers, or the same person closes a thought.
const TURNS: &[&str] = &[
    "yeah",
    "yes",
    "exactly",
    "absolutely",
    "right",
    "wow",
    "awesome",
    "thank",
    "thanks",
];
/// They tie a line to the one before it, and it often makes sense without them.
const JOINS: &[&str] = &["and", "but", "or", "at", "pero", "tapos", "kaya", "saka"];
const GOES_ON: &[&str] = &["and", "but", "because", "or", "which", "also", "then"];
/// Words that say nothing about what a line is about.
const PLAIN: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "for", "from", "i", "if", "in", "is",
    "it", "of", "on", "or", "so", "that", "this", "to", "was", "we", "with", "you", "your", "they",
    "their", "there", "what", "when", "where", "why", "how", "like", "um", "uh", "have", "has",
    "had", "not", "were", "our", "us", "he", "she", "his", "her", "its", "it's", "that's", "we're",
    "they're", "you're", "i'm", "we've", "i've", "will", "would", "can", "could", "just", "about",
    "into", "also", "then", "than", "them", "these", "those", "which", "who", "more", "some",
    "all", "do", "does", "did", "going", "gonna", "get", "got", "really", "very", "well", "now",
    "know", "mean", "thing", "things", "because", "been", "being", "out", "up", "down", "over",
    "here", "okay", "yeah", "let", "let's", "don't", "ang", "mga", "ay", "ko", "mo", "yung", "ito",
    "kasi", "pero", "naman", "lang", "din", "rin", "po", "ba", "si", "ni", "para", "may", "nila",
    "niya", "siya", "sila", "kami", "tayo", "namin", "natin", "ng", "na", "sa", "at",
];

/// Whole sentences. The end marks of a speech model say where one ends, so a breath in the middle
/// ends nothing. Without such marks the pauses and the words have to do.
pub fn whole_sentences(transcript: &Transcript) -> Vec<Sentence> {
    /// Nobody breathes this long inside a sentence.
    const BREAK: f64 = 2.5;
    let parts = transcript.sentences();
    let marked = parts.iter().filter(|part| ended(&part.text)).count();
    let words = &transcript.words;
    if marked * 60 < words.len() {
        let pieces = parts.into_iter().flat_map(|part| apart(words, part));
        let named = pieces.map(|piece| Sentence {
            text: written(&piece.text, true, true),
            ..piece
        });
        return named.collect();
    }
    let mut out: Vec<Sentence> = Vec::with_capacity(parts.len());
    for part in parts {
        match out.last_mut() {
            Some(open) if !ended(&open.text) && part.start - open.end < BREAK => {
                (open.end_word, open.end) = (part.end_word, part.end);
                open.text.push(' ');
                open.text.push_str(&part.text);
            }
            _ => out.push(part),
        }
    }
    let pieces = out.into_iter().flat_map(|sentence| apart(words, sentence));
    pieces.collect()
}

/// Whether the speech model ended a sentence with `text`. A quote mark or an emoji can follow the
/// end mark.
pub fn ended(text: &str) -> bool {
    text.trim_end_matches(|c: char| !c.is_alphanumeric() && !END.contains(&c))
        .ends_with(END)
}

fn asks(text: &str) -> bool {
    text.trim_end_matches(|c: char| !c.is_alphanumeric() && !END.contains(&c))
        .ends_with('?')
}

fn tokens(text: &str) -> Vec<String> {
    let words = text.split_whitespace();
    let words = words.map(|word| clean_token(&word.replace('\u{2019}', "'")));
    words.filter(|word| !word.is_empty()).collect()
}

/// How many of `tokens` only clear the throat.
fn mild(tokens: &[String]) -> usize {
    skips(tokens).0
}

/// [`mild`], and whether one of those words explains the line before: "I mean, he put it together."
fn skips(tokens: &[String]) -> (usize, bool) {
    let (mut at, mut explains) = (0, false);
    while let Some(opener) = MILD.iter().find(|opener| {
        let rest = &tokens[at..];
        rest.len() > opener.len() && rest.iter().zip(**opener).all(|(a, b)| a == b)
    }) {
        at += opener.len();
        explains |= EXPLAINS.contains(opener);
    }
    (at, explains)
}

fn about(token: &str) -> bool {
    !PLAIN.contains(&token)
        && (token.chars().count() > 2 || token.chars().all(|c| c.is_ascii_digit()))
}

/// How well `text` can be the first thing somebody hears or reads, 0 to 1. Nothing when it needs
/// what was said before: "Did it?", "That is why.", "Yeah, absolutely.", "What about you?"
pub fn stands_alone(text: &str) -> f64 {
    let first = text.split_whitespace().next().unwrap_or_default();
    let said = tokens(text);
    let replies = |word: &String| REPLIES.contains(&word.as_str());
    let letter = first.chars().find(|c| c.is_alphanumeric());
    if letter.is_none_or(char::is_lowercase)
        || said.first().is_some_and(replies) && first.ends_with([',', '.', '!'])
    {
        return 0.0;
    }
    let (skipped, explains) = skips(&said);
    if explains {
        return 0.0;
    }
    let rest: Vec<&str> = said[skipped..].iter().map(String::as_str).collect();
    let [word, next, ..] = rest[..] else {
        return 0.0;
    };
    if rest.len() < 3 || reacts(&said) {
        return 0.0;
    }
    let mut worth: f64 = if skipped > 0 { 0.88 } else { 1.0 };
    let tagalog = || rest.iter().any(|word| TAGALOG.contains(word));
    if LEANS.contains(&word) || LEANS_IN_TAGALOG.contains(&word) && tagalog() {
        // "This structure for a story" says itself what it points at.
        if !["this", "these"].contains(&word) || !about(next) {
            return 0.0;
        }
        worth -= 0.45;
    }
    if matches!(
        rest[..],
        ["as", "you" | "i" | "we", "said" | "mentioned", ..]
    ) {
        return 0.0;
    }
    if tagalog() && !asks(text) {
        let has = |words: &[&str]| rest.iter().any(|word| words.contains(word));
        if !has(TAGALOG_ABOUT) {
            return 0.0;
        }
        if has(TAGALOG_POINTS) {
            worth -= 0.45;
        }
    }
    // An example is one of something.
    let example = |pair: &[&str]| matches!(pair, ["for", "example" | "instance"]);
    if rest.windows(2).take(3).any(example) || rest.iter().take(3).any(|word| *word == "halimbawa")
    {
        return 0.0;
    }
    if asks(text) {
        let topics = rest.iter().filter(|word| about(word)).count();
        if asks_about_that(&rest) || topics < 2 || next == "about" {
            return 0.0;
        }
    }
    let one_of_several = [
        "one", "ones", "other", "same", "second", "third", "next", "last",
    ];
    if word == "another" || word == "the" && one_of_several.contains(&next) {
        worth -= 0.45;
    }
    if rest.iter().take(4).any(|word| *word == "also") {
        worth -= 0.3;
    }
    // "Pilipino pa lang" adds to something, and does not say to what.
    let adds = ["pa", "lang", "din", "rin", "naman", "nga", "daw", "raw"];
    let whole = ["ang", "si", "ay", "may", "ako", "tayo", "kayo", "ka"];
    let any = |list: &[&str]| rest.iter().any(|word| list.contains(word));
    if rest.len() < 5 && any(&adds) && !any(&whole) {
        return 0.0;
    }
    if word == next {
        worth -= 0.45;
    }
    // "How much sample we might pick up" is the end of a sentence, or a question.
    if word == "how" && ["much", "many", "far", "long", "often"].contains(&next) && !asks(text) {
        return 0.0;
    }
    // "I wonder if they are going to shake": nobody knows who they are.
    let opens = [
        "i", "we", "you", "if", "when", "what", "as", "where", "how", "why", "once", "after",
        "before", "while",
    ];
    let someone = ["they", "them", "they're", "he", "him", "she"];
    if opens.contains(&word) && rest.iter().take(6).any(|word| someone.contains(word)) {
        worth -= 0.45;
    }
    // Who somebody is, is no reason to watch.
    let hello = ["i'm", "welcome", "hello", "hi", "kumusta", "kamusta"];
    if hello.contains(&word) || matches!((word, next), ("my", "name") | ("ako", "si")) {
        worth -= 0.5;
    }
    let refers = ["answer", "question", "questions"];
    if rest.iter().take(9).any(|word| refers.contains(word)) {
        worth -= 0.3;
    }
    worth.max(0.0)
}

/// Tells somebody what to do on a screen or with their hands.
const DOES: &[&str] = &[
    "click",
    "tap",
    "cut",
    "highlight",
    "scroll",
    "type",
    "paste",
    "select",
    "save",
    "open",
    "drag",
    "add",
    "put",
    "choose",
    "copy",
    "press",
    "enter",
    "delete",
    "pindutin",
    "ilagay",
    "buksan",
    "piliin",
    "i-click",
    "i-save",
    "i-type",
    "right-click",
    "double-click",
    "lagyan",
    "ihalo",
];

/// Promises what comes next: "They fall into two categories." "The analogy I use is an ice skater."
static ANNOUNCES: LazyLock<Regex> = LazyLock::new(|| {
    signs(
        r"\b(two|three|four|five|six|seven|several|[2-9]|dalawang|tatlong|apat na|limang|ilang)( \S+){0,3} (things|ways|reasons|categories|kinds|types|steps|parts|tips|options|points|problems|challenges|mistakes|questions|bagay|dahilan|paraan|klase|parte|hakbang|tanong)\b
        |\b(analogy|trick|secret|sikreto)\b.{0,40} (is|ay)\b
        |\b(an|this|one) example\b
        |\b(for example|halimbawa)$
        |\b(let me|i'll) (show|explain|tell|give)\b
        |\bquestion for (you|both)\b
        |\bif you think about\b
        |\bhere's (how|why|what)\b
        |\b(is|are) called\b|\btinatawag na\b
        |\bthe following\b|\bas follows\b
        |\bwhat (i|we)('ve)? (found|learned|noticed)\b
        |\b(ganito|heto|eto) (ang|yung|lang)\b",
    )
});
/// Tries the line, before anybody says something: "How do you hear me?"
static CALLS: LazyLock<Regex> = LazyLock::new(|| {
    signs(
        r"\b(how do you (hear|read)|can you hear) (me|us)\b
        |\bloud and clear\b|\bdo you copy\b|\bstand ?by for\b
        |\b(voice|mic|sound) check\b|\btesting testing\b
        |\bare we (live|rolling|recording)\b
        |\bnaririnig (niyo|nyo|mo) (ba )?ako\b",
    )
});
/// Shows what a step led to: "You'll notice that it's now blue."
static SHOWS: LazyLock<Regex> = LazyLock::new(|| {
    signs(
        r"\byou'll (now )?(notice|see|get|have)\b|\byou (can|should) now see\b
        |\b(it|you|we) now (has|have|see)\b|\bthis is what\b
        |\bmakikita (mo|niyo|nyo|natin)\b|\bayan na\b",
    )
});

fn signs(pattern: &str) -> Regex {
    let one = pattern.split('\n').map(str::trim).collect::<String>();
    Regex::new(&one).expect("a pattern of ours")
}

/// `text` without the "and" that ties it to the line before.
pub(super) fn untied(text: &str) -> String {
    match text.split_once(char::is_whitespace) {
        Some((first, rest)) if JOINS.contains(&clean_token(first).as_str()) => {
            written(rest, true, false)
        }
        _ => text.to_owned(),
    }
}

/// Whether a line that the speech model did not begin may well be the middle of a sentence.
pub(super) fn begins_unsure(text: &str) -> bool {
    let words = tokens(text);
    let word = |at: usize| words.get(at).map_or("", String::as_str);
    opens(word(0), word(1)) < 0.3
}

/// Whether a question is about something that was said before it: "Was that disappointing for you?"
/// But "What does it feel like to live up there?" says itself what "it" is.
fn asks_about_that(words: &[&str]) -> bool {
    const THAT: [&str; 6] = ["it", "that", "this", "them", "those", "they"];
    let Some(at) = words.iter().take(3).position(|word| THAT.contains(word)) else {
        return false;
    };
    let rest = &words[at + 1..];
    let says = rest
        .iter()
        .skip(1)
        .any(|word| ["to", "that", "when", "if"].contains(word));
    words[at] != "it" || rest.len() < 5 || !says
}

fn reacts(tokens: &[String]) -> bool {
    tokens.len() <= 5 && tokens.iter().all(|word| REACTS.contains(&word.as_str()))
}

/// `text` without what only leads up to it, as a name for what follows: "So the surface of Bennu
/// was unexpected." is "The surface of Bennu was unexpected".
pub(super) fn headline(text: &str, max: usize) -> String {
    let words = text
        .split_whitespace()
        .filter(|word| !clean_token(word).is_empty());
    let words: Vec<&str> = words.collect();
    let mut from = mild(&tokens(text));
    if asks(text) && text.chars().count() > max {
        from = question(&words).unwrap_or(from);
    }
    let mut out = String::new();
    for word in &words[from..] {
        if !out.is_empty() && out.chars().count() + word.chars().count() + 1 > max {
            out.truncate(out.trim_end_matches([',', ';', ':', '.']).len());
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    let mut letters = out.trim_end_matches(['.', ',']).chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// Where the question begins in "Joanne, tell me, how did you become an engineer?".
fn question(words: &[&str]) -> Option<usize> {
    const ASKS: [&str; 13] = [
        "how", "what", "why", "when", "where", "who", "which", "do", "does", "did", "is", "are",
        "can",
    ];
    let begins = |at: &usize| {
        words[at - 1].ends_with(',') && ASKS.contains(&clean_token(words[*at]).as_str())
    };
    (1..words.len()).rev().find(begins)
}

/// The question inside a long sentence that asks one, as word numbers, when it is short and makes
/// sense alone: "how did you decide to become an engineer" of "So Joanne, tell me, how did you decide
/// to become an engineer and what was it like?"
pub fn question_in(words: &[&str], most: usize) -> Option<Range<usize>> {
    /// What a question needs to say something.
    const LEAST: usize = 5;
    let last = words.last().filter(|word| asks(word));
    let from = last.and_then(|_| question(words))?;
    let word = |at: usize| clean_token(words[at]);
    // "If you went to the moon, what would you do?" is not about what somebody does.
    let needed = ["if", "when", "since", "because", "as", "after"];
    if (0..from).any(|at| needed.contains(&word(at).as_str())) {
        return None;
    }
    let goes_on = ["and", "or", "but", "so", "because", "if", "when"];
    let stops =
        |at: &usize| words[at - 1].ends_with([',', ';']) || goes_on.contains(&word(*at).as_str());
    let to = (from + LEAST..words.len()).find(stops);
    let to = to.unwrap_or(words.len());
    let says = words[from..to].join(" ") + "?";
    let mut letters = says.chars();
    let first = letters.next()?.to_uppercase();
    let says: String = first.chain(letters).collect();
    (to - from <= most && stands_alone(&says) > 0.9).then_some(from..to)
}

/// One sentence of a [`Talk`].
pub(super) struct Line {
    pub sentence: Sentence,
    tokens: Vec<String>,
    /// What it is about, as numbers of [`Talk::weight`], in order.
    pub topics: Vec<usize>,
}

impl Line {
    pub fn asks(&self) -> bool {
        asks(&self.sentence.text)
    }

    pub fn ends(&self) -> bool {
        ended(&self.sentence.text)
    }

    /// "I am..." and then something else.
    pub fn breaks_off(&self) -> bool {
        let text = self.sentence.text.trim_end();
        self.tokens.len() < 4 && (text.ends_with("...") || text.ends_with('…'))
    }

    /// It only reacts to what somebody else said.
    pub fn reacts(&self) -> bool {
        reacts(&self.tokens)
    }

    /// "Is there a chance that you go together" is a question also when the speech model missed its
    /// mark and ran on into the answer.
    pub fn begins_to_ask(&self) -> bool {
        const VERBS: [&str; 14] = [
            "is", "are", "was", "were", "do", "does", "did", "can", "could", "would", "will",
            "have", "has", "should",
        ];
        const WHO: [&str; 10] = [
            "there", "you", "we", "they", "it", "he", "she", "i", "this", "that",
        ];
        let words = &self.tokens[mild(&self.tokens)..];
        let inverted = |pair: &[String]| VERBS.contains(&&*pair[0]) && WHO.contains(&&*pair[1]);
        let wonders = |pair: &[String]| pair[0] == "i" && pair[1] == "wonder";
        self.asks() || (words.get(..2)).is_some_and(|pair| inverted(pair) || wonders(pair))
    }

    /// "There's an uncertainty." says little without what is around it.
    pub fn is_brief(&self) -> bool {
        self.tokens.len() < 4 && !self.asks() && !self.reacts()
    }

    /// What the question or the answer is about has to be known: "Was that disappointing for you?"
    pub fn asks_about_that(&self) -> bool {
        let words = self.tokens[mild(&self.tokens)..].iter();
        let words: Vec<&str> = words.map(String::as_str).collect();
        self.begins_to_ask() && asks_about_that(&words)
    }

    /// "Or were you glad?" is the second half of a question.
    pub fn asks_or(&self) -> bool {
        self.begins_to_ask() && self.tokens.first().is_some_and(|word| word == "or")
    }

    /// "One stops the motion": one of those that were named before.
    pub fn is_one_of_them(&self) -> bool {
        let words = &self.tokens[mild(&self.tokens)..];
        matches!(words, [one, verb, ..] if one == "one" && verb.ends_with('s'))
    }

    pub fn announces(&self) -> bool {
        /// What it names after this it does not owe.
        const LAST: usize = 26;
        let from = self.tokens.len().saturating_sub(LAST);
        ANNOUNCES.is_match(&self.tokens[from..].join(" "))
    }

    pub fn calls(&self) -> bool {
        CALLS.is_match(&self.tokens.join(" "))
    }

    /// How much happens in it, 0 to 1: steps, and what comes of them. Less when it takes many words.
    pub fn step(&self) -> f64 {
        const SHORT: f64 = 16.0;
        let steps: HashSet<&String> = (self.tokens.iter())
            .filter(|word| DOES.contains(&word.as_str()))
            .collect();
        let shows = SHOWS.is_match(&self.tokens.join(" "));
        let much = (0.3 * steps.len() as f64).min(0.6) + if shows { 0.4 } else { 0.0 };
        much * (SHORT / self.tokens.len().max(1) as f64).min(1.0)
    }

    /// How much of it looks for words, 0 to 1.
    pub fn wavers(&self) -> f64 {
        const LOOKS: [&[&str]; 6] = [
            &["you", "know"],
            &["i", "mean"],
            &["kind", "of"],
            &["uh"],
            &["um"],
            &["like"],
        ];
        let count = |words: &[&str]| {
            let said = self.tokens.windows(words.len());
            said.filter(|said| said.iter().zip(words).all(|(a, b)| a == b))
                .count()
        };
        let all: usize = LOOKS.iter().map(|words| count(words)).sum();
        (all as f64 / self.tokens.len().max(4) as f64).min(1.0)
    }

    /// "And you can change it": it goes on, or nobody knows yet what "it" is.
    pub fn goes_on(&self) -> bool {
        const VERBS: [&str; 7] = ["change", "use", "see", "want", "need", "think", "say"];
        const THINGS: [&str; 7] = ["it", "them", "they", "he", "she", "those", "'yan"];
        let first = self.tokens.first().map_or("", String::as_str);
        let words = &self.tokens[mild(&self.tokens)..];
        let word = |at: usize| words.get(at).map_or("", String::as_str);
        if JOINS.contains(&first) || (word(0), word(1)) == ("only", "then") {
            return true;
        }
        // "When you orbit a larger body, that's in the noise": what is?
        let text = self.sentence.text.to_lowercase();
        let when = ["when", "if", "once", "with", "for"].contains(&word(0));
        let points = |rest: &str| {
            ["that's ", "that is ", "those "]
                .iter()
                .any(|w| rest.starts_with(w))
        };
        if when && text.split_once(", ").is_some_and(|(_, rest)| points(rest)) {
            return true;
        }
        // The first word that says what it is about, or the first that points.
        let mut early = (0..words.len().min(7)).filter_map(|at| {
            let points = THINGS.contains(&word(at))
                || matches!(word(at), "that" | "this") && !about(word(at + 1));
            let plain = |list: &[&str]| list.contains(&word(at));
            let names = about(word(at)) && !plain(DOES) && !plain(&VERBS);
            (points || names).then_some(points)
        });
        early.next().unwrap_or(false)
    }

    /// The words it points at: "that asteroid map".
    pub fn points_at(&self) -> impl Iterator<Item = String> + '_ {
        let points = |at: &usize| {
            ["that", "those", "this", "these", "such"].contains(&self.tokens[*at].as_str())
                && self.tokens.get(at + 1).is_some_and(|next| about(next))
        };
        let from = (0..self.tokens.len()).filter(points);
        let named = from.flat_map(|at| self.tokens[at + 1..].iter().take(3));
        named.filter(|word| about(word)).map(|word| stem(word))
    }

    pub fn stems(&self) -> impl Iterator<Item = String> + '_ {
        let words = self.tokens.iter().filter(|word| about(word));
        words.map(|word| stem(word))
    }

    /// Said to somebody: "I know you two are friends."
    pub fn speaks_to_you(&self) -> bool {
        const YOU: [&str; 11] = [
            "you", "your", "you're", "you've", "ikaw", "ka", "mo", "kayo", "nyo", "niyo", "ninyo",
        ];
        self.tokens.iter().any(|word| YOU.contains(&word.as_str()))
    }

    /// Somebody else takes over with a "yeah".
    pub fn turns(&self) -> bool {
        let first = self.tokens.first().map_or("", String::as_str);
        TURNS.contains(&first)
    }

    /// "Thank you for watching." "That's the end of the video."
    pub fn says_goodbye(&self) -> bool {
        let said = self.tokens.join(" ");
        let first = |words: &str| said.starts_with(words);
        first("thank you")
            || first("thanks")
            || ["bye", "goodbye", "paalam", "salamat"]
                .iter()
                .any(|word| self.tokens.iter().any(|token| token == word))
            || [
                "see you",
                "end of the video",
                "thank you so much",
                "for watching",
            ]
            .iter()
            .any(|words| said.contains(words))
    }

    /// Nobody speaks this fast. A speech model stuck on one phrase does.
    fn too_fast(&self) -> bool {
        self.sentence.end - self.sentence.start < 0.12 * self.tokens.len() as f64
    }
}

/// The lines of a transcript and what their words are worth.
pub(super) struct Talk {
    pub lines: Vec<Line>,
    /// How much each topic word says: one that is in every line says little.
    weight: Vec<f64>,
    /// How many lines each topic word is in.
    pub lines_with: Vec<usize>,
}

/// The same told two times: seconds of the recording for each.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Told {
    pub first: (f64, f64),
    pub again: (f64, f64),
    /// One take right after the other, line for line. Otherwise it may be meant.
    pub sure: bool,
    pub score: f64,
}

impl Talk {
    pub fn new(transcript: &Transcript) -> Self {
        let mut known: HashMap<String, usize> = HashMap::new();
        let mut lines_with: Vec<usize> = Vec::new();
        let lines: Vec<Line> = whole_sentences(transcript)
            .into_iter()
            .map(|sentence| {
                let tokens = tokens(&sentence.text);
                let topics = tokens.iter().filter(|token| about(token));
                let mut topics: Vec<usize> = topics
                    .map(|token| {
                        let next = known.len();
                        *known.entry(stem(token)).or_insert(next)
                    })
                    .collect();
                topics.sort_unstable();
                topics.dedup();
                lines_with.resize(known.len(), 0);
                for &topic in &topics {
                    lines_with[topic] += 1;
                }
                Line {
                    sentence,
                    tokens,
                    topics,
                }
            })
            .collect();
        let count = lines.len() as f64;
        let weight = lines_with.iter();
        let weight = weight.map(|with| (1.0 + count / *with as f64).ln());
        Talk {
            weight: weight.collect(),
            lines,
            lines_with,
        }
    }

    fn worth(&self, topics: &[usize]) -> f64 {
        topics.iter().map(|topic| self.weight[*topic]).sum()
    }

    /// How much two sets of topic words are the same, 0 to 1.
    fn alike(&self, a: &[usize], b: &[usize]) -> f64 {
        let both = self.worth(&common(a, b));
        2.0 * both / (self.worth(a) + self.worth(b)).max(1e-9)
    }

    /// Whether line `at` answers a question asked just before it.
    pub fn answers(&self, at: usize) -> bool {
        let before = self.lines[..at].iter().rev().find(|line| !line.reacts());
        before.is_some_and(Line::asks) && !self.lines[at].asks()
    }

    /// How much something new begins with line `at`, 0 to 1: after a silence, with a question, or
    /// when somebody reacts to what was said. Little when it goes on with the line before.
    pub fn begins(&self, at: usize) -> f64 {
        if at == 0 || at >= self.lines.len() {
            return 1.0;
        }
        let (before, line) = (&self.lines[at - 1], &self.lines[at]);
        let pause = line.sentence.start - before.sentence.end;
        let mut new = 0.3 * pause.clamp(0.0, 2.0);
        let first = line.tokens.first().map_or("", String::as_str);
        let (skipped, explains) = skips(&line.tokens);
        let word = line.tokens.get(skipped).map_or("", String::as_str);
        // "Did it?" goes on with what was said.
        if line.asks() && stands_alone(&line.sentence.text) > 0.0 {
            new += 0.4;
        }
        new += if line.reacts() || line.turns() {
            0.35
        } else if GOES_ON.contains(&first) || LEANS.contains(&word) || explains {
            -0.35
        } else if skipped > 0 {
            0.05
        } else {
            0.15
        };
        if !line.reacts() {
            new -= 0.25 * self.alike(&before.topics, &line.topics);
        }
        new.clamp(0.0, 1.0)
    }

    /// How much a clip falls apart when it goes on across the start of each line, 0 to 1: after a
    /// long silence with something else on the other side, or into the next question.
    pub fn breaks(&self) -> Vec<f64> {
        const LONG: f64 = 2.0;
        let lines = &self.lines;
        let topics = |lines: &[Line]| {
            let mut topics: Vec<usize> = lines.iter().flat_map(|l| l.topics.clone()).collect();
            topics.sort_unstable();
            topics.dedup();
            topics
        };
        let breaks = (0..lines.len()).map(|at| {
            if at == 0 || lines[at - 1].asks() {
                // Somebody may think about the answer for a while.
                return 0.0;
            }
            let pause = lines[at].sentence.start - lines[at - 1].sentence.end;
            let before = topics(&lines[at.saturating_sub(3)..at]);
            let after = topics(&lines[at..lines.len().min(at + 3)]);
            let shift = pause.clamp(0.0, LONG) / LONG * (1.0 - self.alike(&before, &after));
            if lines[at].asks() {
                shift.max(0.6)
            } else {
                shift
            }
        });
        breaks.collect()
    }

    /// What is told twice, also in other words and with something in between: takes of one answer.
    /// A line on its own is no proof, since people come back to a word they like. Several of them in
    /// the same order are.
    pub fn told_twice(&self) -> Vec<Told> {
        /// Two takes are not further apart than this.
        const FAR: f64 = 600.0;
        /// A take leaves out or adds at most this many lines in a row.
        const SKIPS: usize = 7;
        const ALIKE: f64 = 0.4;
        const SAME: f64 = 0.8;
        let lines = &self.lines;
        let mut with: Vec<Vec<usize>> = vec![Vec::new(); self.weight.len()];
        let mut pairs: Vec<(usize, usize, f64)> = Vec::new();
        let mut copies = vec![0; lines.len()];
        for (j, line) in lines.iter().enumerate() {
            let near = |i: &usize| line.sentence.start - lines[*i].sentence.end <= FAR;
            // How many topic words each earlier line shares.
            let mut shared: HashMap<usize, usize> = HashMap::new();
            for &topic in &line.topics {
                for &i in with[topic].iter().rev().take_while(|i| near(i)) {
                    *shared.entry(i).or_default() += 1;
                }
                with[topic].push(j);
            }
            for (i, count) in shared {
                if count < 2 || line.too_fast() || lines[i].too_fast() {
                    continue;
                }
                let alike = self.alike(&lines[i].topics, &line.topics);
                if alike >= SAME {
                    copies[i] += 1;
                    copies[j] += 1;
                }
                if alike >= ALIKE {
                    pairs.push((i, j, alike));
                }
            }
        }
        // A line that comes back again and again is meant: a refrain, or a step done several times.
        pairs.retain(|(i, j, _)| copies[*i] < 2 && copies[*j] < 2);
        pairs.sort_by_key(|(i, j, _)| (*i, *j));

        // The best row of pairs that ends with each: its score, the pair before, where it began.
        let mut rows: Vec<(f64, Option<usize>, usize)> = Vec::with_capacity(pairs.len());
        for (at, &(i, j, alike)) in pairs.iter().enumerate() {
            let mut best = (alike, None, at);
            for (before, &(a, b, _)) in pairs[..at].iter().enumerate().rev() {
                if i - a > SKIPS {
                    break;
                }
                let (score, _, began) = rows[before];
                let follows = a < i && b < j && j - b <= SKIPS && i < pairs[began].1;
                if follows && score + alike > best.0 {
                    best = (score + alike, Some(before), began);
                }
            }
            rows.push(best);
        }
        let mut order: Vec<usize> = (0..rows.len()).collect();
        order.sort_by(|a, b| rows[*b].0.total_cmp(&rows[*a].0).then(a.cmp(b)));
        let mut used = vec![false; lines.len()];
        let mut told = Vec::new();
        for end in order {
            let (score, _, began) = rows[end];
            let mut count = 1;
            let mut at = end;
            while let Some(before) = rows[at].1 {
                (at, count) = (before, count + 1);
            }
            let first = pairs[began].0..pairs[end].0 + 1;
            let again = pairs[began].1..pairs[end].1 + 1;
            if first.clone().chain(again.clone()).any(|line| used[line]) {
                continue;
            }
            let Some(sure) = self.is_retake(&first, &again, score, count) else {
                continue;
            };
            // What is left of the first take up to the second one belongs to it.
            let first = if sure {
                first.start..again.start
            } else {
                first
            };
            for line in first.clone().chain(again.clone()) {
                used[line] = true;
            }
            told.push(Told {
                first: self.time(&first),
                again: self.time(&again),
                sure,
                score,
            });
        }
        told.sort_by(|a, b| a.first.0.total_cmp(&b.first.0));
        told
    }

    /// Whether the lines `again` tell what `first` told: `Some(true)` when that is certain. `score`
    /// is how alike the `count` pairs of lines in them are, added up.
    fn is_retake(
        &self,
        first: &Range<usize>,
        again: &Range<usize>,
        score: f64,
        count: usize,
    ) -> Option<bool> {
        let topics = |lines: &Range<usize>| {
            let lines = self.lines[lines.clone()].iter();
            let mut topics: Vec<usize> = lines.flat_map(|line| line.topics.clone()).collect();
            topics.sort_unstable();
            topics.dedup();
            topics
        };
        let words = |lines: &Range<usize>| -> usize {
            let lines = self.lines[lines.clone()].iter();
            lines.map(|line| line.tokens.len()).sum()
        };
        let (a, b) = (topics(first), topics(again));
        let both = self.worth(&common(&a, &b));
        // How much of the shorter one is in the other.
        let covered = both / self.worth(&a).min(self.worth(&b)).max(1e-9);
        let apart = self.lines[again.start].sentence.start - self.lines[first.end - 1].sentence.end;
        let between = &self.lines[first.end..again.start];
        let talk: f64 = between
            .iter()
            .map(|line| line.sentence.end - line.sentence.start)
            .sum();
        let next_to = between.len() <= 2 && talk <= 12.0;
        let long = words(first).min(words(again));
        if count >= 3 && covered >= 0.5 && score >= 1.6 && long >= 20 && next_to {
            return Some(true);
        }
        let maybe = match count {
            1 => score >= 0.8 && common(&a, &b).len() >= 5 && apart <= 120.0,
            2 => covered >= 0.6 && self.alike(&a, &b) >= 0.5 && long >= 12 && apart <= 30.0,
            _ => covered >= 0.5 && long >= 20 && (score >= 2.4 || apart <= 120.0),
        };
        maybe.then_some(false)
    }

    fn time(&self, lines: &Range<usize>) -> (f64, f64) {
        (
            self.lines[lines.start].sentence.start,
            self.lines[lines.end - 1].sentence.end,
        )
    }
}

/// What is in both of two sorted lists.
fn common(a: &[usize], b: &[usize]) -> Vec<usize> {
    let also = |topic: &&usize| b.binary_search(topic).is_ok();
    a.iter().filter(also).copied().collect()
}

/// A word without its ending, so "landed" and "landing" are one, and "five" is "5".
fn stem(token: &str) -> String {
    const DIGITS: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    if let Some(at) = DIGITS.iter().position(|digit| *digit == token) {
        return (at + 1).to_string();
    }
    let token = token.strip_suffix("'s").unwrap_or(token);
    let endings = ["ings", "ing", "edly", "ed", "ies", "es", "ly", "s"];
    let stems = endings.iter().filter_map(|end| token.strip_suffix(end));
    let mut stems = stems.filter(|stem| stem.chars().count() >= 4);
    stems.next().unwrap_or(token).to_owned()
}
