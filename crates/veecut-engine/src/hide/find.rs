//! Which words on a screen are meant by "the names", "the links" or a text somebody typed.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use super::read::Word;

/// First names: FreeBSD's `propernames`, and some that are common in the Philippines.
static FIRST: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    include_str!("../../assets/names/first-names.txt")
        .lines()
        .collect()
});
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    let sites = "com|net|org|io|ph|co|me|app|dev|ai|gg|ly";
    // "example.comftn/maria" is a misread "example.com/in/maria".
    Regex::new(&format!(
        r"(?i)://|\bwww\b|\b[\w-]+\.({sites})(\w{{0,3}}/|$)|/in/|%2F"
    ))
    .expect("valid")
});
static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\w.+-]+@[\w-]+\.\w{2,}").expect("valid"));
static HANDLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[(\[]?@[A-Za-z][\w.-]{2,}").expect("valid"));
static PHONE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\+|\b0|\()\d[\d ().-]{7,}\d\b").expect("valid"));

/// Words of menus and buttons that begin with a capital. Two of them are no name.
const MENU: &str = "a about by dear hello hey hi mr mrs ms account accounts activity add ago agent ai all an and announcements api app \
    apps assignment assistant automation back become build business calendar campaigns channel chat \
    clear click close code comment comments community company computer connect contact content control \
    copy create customer dashboard data day days delete design desktop developer discord discussion \
    docs download edit email enter events expanded explore export featured feed file files find follow \
    followers for free from general get go google group groups help hide history home how image import \
    in inbox info install invite is it join just latest leaderboards learn learning like link linkedin \
    links list load log login main manage manager marketing media members menu message messages more my \
    name network new next no not note notes notifications now of off on open or order other our page \
    pages paid password paste people personal photo plan play plugin plugins post posts premium pricing \
    private product products profile project projects public quick read recent reply report review \
    reviews save scheduled search see select send server service services settings share show sign skills \
    social space specialist start status store submission subscribe suggestions support system task tasks team \
    template templates terms test text the this time to today tools top training tutorial update upload \
    use user users version video videos view virtual web website week welcome what why with work \
    workflow workflows write yesterday you your youtube mon tue wed thu fri sat sun jan feb mar apr jun jul aug sep oct \
    ui ux hr pr tv pc seo sms faq url pdf csv crm ceo cto vip usa uk ip os diy gpt llm mcp nov dec monday tuesday wednesday thursday friday saturday sunday january february march april \
    july september october november december city";

/// The groups somebody can ask for. Anything else is a text to look for.
pub const GROUPS: [&str; 5] = ["names", "links", "handles", "emails", "numbers"];

/// Letters and digits alone, small: readers get dots, dashes and spaces wrong most.
fn plain(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// "P..3h" and "Santos·2d" without the time that a page writes close behind a name.
pub(super) fn before_time(word: &str) -> &str {
    static TIMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\p{Lu}[\p{L}.]{0,20}?)[.·•,|]*\d{1,2}(?:s|m|min|h|hr|d|w|wk|mo|y|yr)s?$")
            .expect("valid")
    });
    let name = TIMED.captures(word).and_then(|found| found.get(1));
    name.map_or(word, |name| name.as_str())
}

/// A word as in a name: "Santos", "D.", and "SANTOS" where all of it is in capitals.
fn capital(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    let mut letters = word.chars();
    letters.next().is_some_and(char::is_uppercase)
        && letters.all(|c| c.is_alphabetic() || "'’-.".contains(c))
}

pub(crate) fn first_name(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    // "Anna-Lyn"
    if word.contains('-') {
        return word.split('-').all(capital) && word.split('-').any(first_name);
    }
    let mut letters = word.chars();
    let Some(first) = letters.next() else {
        return false;
    };
    let usual: String = first
        .to_uppercase()
        .chain(letters.flat_map(char::to_lowercase))
        .collect();
    capital(word) && word.chars().count() > 1 && FIRST.contains(usual.as_str())
}

/// "dela" and "de los": small words inside a name, never at its end.
pub(crate) fn inside_name(word: &str) -> bool {
    const INSIDE: [&str; 15] = [
        "de", "dela", "delos", "del", "la", "las", "los", "da", "dos", "di", "van", "von", "der",
        "bin", "binti",
    ];
    INSIDE.contains(&word)
}

/// "RJ", "J.R." and "MJC": first names as many people write them, two to four letters.
pub(crate) fn initials(word: &str) -> bool {
    let word = word.trim_end_matches([',', ':']);
    let letters = word.chars().filter(|c| *c != '.').count();
    (2..=4).contains(&letters) && word.chars().all(|c| c == '.' || c.is_uppercase())
}

/// Whether a name ends with this word: a comma or a full stop after more than an initial.
fn ends(word: &str) -> bool {
    word.ends_with([',', ':', ';', '!', '?', ')'])
        || word.ends_with('.') && word.chars().count() > 2
}

/// Whether a name goes on with this word, which is no "[MOD]" or "(you)" behind it.
fn goes_on(word: &str) -> bool {
    let word = before_time(word);
    word.starts_with(char::is_alphabetic) && capital(word) && !in_menu(word)
}

fn in_menu(word: &str) -> bool {
    static WORDS: LazyLock<HashSet<&str>> = LazyLock::new(|| MENU.split_whitespace().collect());
    WORDS.contains(&*plain(word))
}

/// The names in a line: a first name with the capitalised words after it, and up to one before.
fn names(line: &[Word]) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    // "Syra Velasco @syra-velasco-4kQx": a page that spells it twice leaves no doubt.
    for (i, (word, _)) in line
        .iter()
        .enumerate()
        .filter(|(_, (word, _))| HANDLE.is_match(word))
    {
        let handle = plain(word);
        let said = |from: &usize| handle.starts_with(&plain(&text(&line[*from..i])));
        let from = (i.saturating_sub(4)..i).find(said);
        found.extend(
            from.filter(|from| plain(&text(&line[*from..i])).len() > 3)
                .map(|from| from..i),
        );
    }
    // "Syra Velasco · 3rd", as a page writes how well it knows her
    let degree = |word: &str| ["1st", "2nd", "3rd", "3rd+"].contains(&word);
    for i in (2..line.len()).filter(|&i| degree(&line[i].0)) {
        let end = if line[i - 1].0.chars().any(char::is_alphanumeric) {
            i
        } else {
            i - 1
        };
        let from = (0..end)
            .rev()
            .take_while(|&j| end - j <= 4 && goes_on(&line[j].0))
            .last();
        found.extend(from.filter(|from| end - from > 1).map(|from| from..end));
    }
    let mut at = 0;
    while at < line.len() {
        if !first_name(&line[at].0) {
            at += 1;
            continue;
        }
        let mut end = at + 1;
        while end < line.len() && end - at < 6 && !ends(&line[end - 1].0) {
            // "Maria dela Cruz"
            let small = (line[end..].iter().take(3))
                .take_while(|(word, _)| inside_name(word))
                .count();
            match line.get(end + small) {
                Some((word, _)) if goes_on(word) => end += small + 1,
                _ => break,
            }
        }
        // "Syra Mark Bautista", where only the second one is known
        let before = |&j: &usize| goes_on(&line[j].0) && !ends(&line[j].0) && line[j].0.len() > 2;
        let from = (at.saturating_sub(2)..at)
            .rev()
            .take_while(before)
            .last()
            .unwrap_or(at);
        if end - from > 1 {
            found.push(from..end);
        }
        at = end;
    }
    found
}

fn text(words: &[Word]) -> String {
    let words: Vec<&str> = words.iter().map(|(word, _)| before_time(word)).collect();
    words
        .join(" ")
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_owned()
}

/// What the names in these lines are, each once, with how often it is there.
pub(super) fn all_names<'l>(lines: impl Iterator<Item = &'l [Word]>) -> BTreeMap<String, usize> {
    let mut all = BTreeMap::new();
    for line in lines {
        for name in names(line) {
            *all.entry(text(&line[name])).or_default() += 1;
        }
        // "/in/syra-velasco-1a2b3c4d5" and "@syra-velasco-4kQx2Z"
        for (word, _) in line {
            let handle = HANDLE
                .is_match(word)
                .then(|| word.trim_start_matches(['(', '[', '@']))
                .and_then(|name| name.rsplit_once('-'));
            let name = word
                .split_once("/in/")
                .map(|(_, name)| name)
                .or(handle.map(|(name, _)| name));
            let Some(name) = name else {
                continue;
            };
            let parts = name
                .split(['-', '/'])
                .take_while(|part| part.chars().all(|c| c.is_ascii_alphabetic()));
            let parts: Vec<&str> = parts.filter(|part| part.len() > 1).collect();
            if parts.len() > 1 {
                let name = parts
                    .iter()
                    .map(|part| part[..1].to_uppercase() + &part[1..]);
                *all.entry(name.collect::<Vec<_>>().join(" ")).or_default() += 1;
            }
        }
    }
    all
}

/// The @names in these lines, each once. One that is misread in one frame is right in another.
pub(super) fn all_handles<'l>(lines: impl Iterator<Item = &'l [Word]>) -> HashSet<String> {
    let words = lines.flatten().filter(|(word, _)| HANDLE.is_match(word));
    words
        .map(|(word, _)| plain(word))
        .filter(|word| word.len() > 7)
        .collect()
}

/// Lines that could be a name and have no first name VeeCut knows, for the person to decide. A word
/// that a page also writes small is no name. Also a first name on a line of its own, which can be a
/// word ("Mark"), and a name that is cut short ("Syra V.").
pub(super) fn maybe_names<'l>(
    lines: impl Iterator<Item = &'l [Word]> + Clone,
) -> BTreeMap<String, usize> {
    let small: HashSet<String> = (lines.clone().flatten())
        .filter(|(word, _)| word.starts_with(char::is_lowercase))
        .map(|(word, _)| plain(word))
        .collect();
    let mut all = BTreeMap::new();
    for line in lines {
        let part = |word: &str| {
            capital(word)
                && word.chars().skip(1).all(char::is_lowercase)
                && word.chars().count() > 2
                && !in_menu(word)
                && !small.contains(&plain(word))
        };
        let like = |(word, _): &Word| {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            inside_name(word) || word.split('-').all(part)
        };
        // Up to a dot, a dash or an @name behind it
        let said = line
            .iter()
            .take_while(|(word, _)| word.starts_with(char::is_alphabetic))
            .count();
        let said = &line[..said];
        let initial =
            |(word, _): &Word| capital(word) && word.ends_with('.') && word.chars().count() == 2;
        let maybe = match said {
            // "Mark", and "MJV." for "MJ V."
            [(one, _)] => {
                let short = one.strip_suffix('.').is_some_and(|one| {
                    (2..=4).contains(&one.chars().count()) && one.chars().all(char::is_uppercase)
                });
                line.len() == 1 && (first_name(one) || short) && !in_menu(one)
            }
            [(first, _), last] if initial(last) => capital(first) && !in_menu(first),
            // "RJ Tolentino", "Syra dela Paz"
            [first, rest @ .., last] => {
                let full = said.len() - rest.iter().filter(|(word, _)| inside_name(word)).count();
                full <= 3
                    && (like(first) || initials(&first.0) && !in_menu(&first.0))
                    && rest.iter().all(like)
                    && like(last)
                    && ![first, last].iter().any(|(word, _)| inside_name(word))
            }
            [] => false,
        };
        if maybe && names(line).is_empty() {
            *all.entry(text(said)).or_default() += 1;
        }
    }
    all
}

/// What to cover, ready to be looked for in many lines.
pub(super) struct Wanted {
    groups: Vec<String>,
    /// The letters of each text.
    texts: Vec<String>,
}

impl Wanted {
    /// `names` are those that were found before, so that one is also covered where it is cut off or
    /// part of a link.
    pub fn new(what: &[String], names: impl IntoIterator<Item = String>) -> Self {
        let (groups, texts): (Vec<_>, Vec<_>) = what
            .iter()
            .cloned()
            .partition(|what| GROUPS.contains(&what.as_str()));
        let texts = texts.into_iter().chain(names).map(|text| plain(&text));
        Self {
            groups,
            texts: texts.filter(|text| !text.is_empty()).collect(),
        }
    }

    /// The words of a line to cover.
    pub fn in_line(&self, line: &[Word]) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        for group in &self.groups {
            match group.as_str() {
                "names" => found.extend(names(line)),
                "links" => {
                    found.extend(each(line, |word| LINK.is_match(word)).map(|at| tail(line, at)))
                }
                "handles" => {
                    found.extend(each(line, |word| HANDLE.is_match(word)).map(|at| tail(line, at)))
                }
                "emails" => found.extend(each(line, |word| EMAIL.is_match(word))),
                _ => found.extend(numbers(line)),
            }
        }
        for text in &self.texts {
            found.extend(like(line, text));
        }
        found
    }
}

fn each(line: &[Word], is: impl Fn(&str) -> bool) -> impl Iterator<Item = Range<usize>> {
    (0..line.len())
        .filter(move |&i| is(&line[i].0))
        .map(|i| i..i + 1)
}

/// With the end of a link that was read as words of its own: "/in/maria-santos-l a2b".
fn tail(line: &[Word], mut at: Range<usize>) -> Range<usize> {
    while let Some((next, _)) = line.get(at.end) {
        let on = |c: char| "-_=&?%".contains(c);
        let code = next.contains(char::is_alphabetic) && next.contains(char::is_numeric);
        if !(code || line[at.end - 1].0.ends_with(on) || next.starts_with(on)) {
            break;
        }
        at.end += 1;
    }
    at
}

/// "og17" and "sss" as the "0917" and "555" they can be, of the same length.
fn digits(word: &str) -> String {
    let one = |c| match c {
        'o' | 'O' | 'Q' => '0',
        'l' | 'I' | 'i' => '1',
        'z' | 'Z' => '2',
        's' | 'S' => '5',
        'B' => '8',
        'g' | 'q' => '9',
        c => c,
    };
    let out: String = word.chars().map(one).collect();
    match out.chars().all(|c| !c.is_alphabetic()) {
        true => out,
        false => word.to_owned(),
    }
}

/// Phone numbers, whose parts are words of their own.
fn numbers(line: &[Word]) -> Vec<Range<usize>> {
    let mut whole = String::new();
    let starts: Vec<usize> = (line.iter())
        .map(|(word, _)| {
            let at = whole.len();
            whole.push_str(&digits(word));
            whole.push(' ');
            at
        })
        .collect();
    let of = |at: usize| starts.partition_point(|&start| start <= at) - 1;
    let read = |m: &regex::Match| {
        let words = &line[of(m.start())..of(m.end() - 1) + 1];
        words
            .iter()
            .flat_map(|(word, _)| word.chars())
            .filter(char::is_ascii_digit)
            .count()
            > 4
    };
    (PHONE.find_iter(&whole))
        .filter(read)
        .map(|m| of(m.start())..of(m.end() - 1) + 1)
        .collect()
}

/// What a short name can look like to a reader: the L and the J of "LJ S." touch and make a U, and
/// "CJ B." becomes "OB.".
fn readings(name: &str) -> [String; 3] {
    [
        mixed_up(name),
        mixed_up(&name.replace("lj", "u")),
        mixed_up(&name.replace("cj", "o")),
    ]
}

/// Short names have no letter to spare, and readers mix these up in them: "RJU." for "RJ V.", "WC."
/// for "MJ C.". Too much is covered rather than too little.
fn mixed_up(name: &str) -> String {
    let letters = name.replace("mj", "w");
    let one = |c| match c {
        'u' => 'v',
        'j' | 'l' | 't' | '1' => 'i',
        '0' | 'q' => 'o',
        'g' => 'c',
        '5' => 's',
        '8' => 'b',
        c => c,
    };
    letters.chars().map(one).collect()
}

/// Where `wanted` (letters only) is in a line, a wrong letter in six allowed. At the ends of a line
/// the larger half of it is enough: the window or another one cuts it off there.
fn like(line: &[Word], wanted: &str) -> Vec<Range<usize>> {
    let letters = line.iter().map(|(word, _)| plain(before_time(word)));
    let letters: Vec<String> = letters.collect();
    let length = wanted.chars().count();
    let wrong = length / 6;
    let short = (2..=4).contains(&length).then(|| readings(wanted));
    let mut found = Vec::new();
    for from in 0..line.len() {
        let mut said = String::new();
        for (to, word) in letters.iter().enumerate().skip(from) {
            said.push_str(word);
            let now = said.chars().count();
            // "maria-santos-1a2b3c4d5" in a link
            let inside = from == to && length >= 6 && said.contains(wanted);
            let cut = now * 5 >= length * 3
                && now >= 4
                && now < length
                && (to + 1 == line.len() && wanted.starts_with(&said)
                    || from == 0 && wanted.ends_with(&said));
            let capitals = || {
                line[from..=to]
                    .iter()
                    .all(|(word, _)| !before_time(word).contains(char::is_lowercase))
            };
            // Vision loses the J of "TJ L." alone on its line.
            let bare = || from == 0 && to + 1 == line.len() && wanted.contains('j');
            let mixed = short.as_ref().is_some_and(|short| {
                short.contains(&mixed_up(&said))
                    || now > 1 && bare() && mixed_up(&said) == mixed_up(&wanted.replace('j', ""))
            }) && capitals();
            if inside
                || cut
                || mixed
                || now.abs_diff(length) <= wrong && apart(&said, wanted) <= wrong
            {
                found.push(from..to + 1);
                break;
            }
            if now > length + wrong {
                break;
            }
        }
    }
    found
}

/// How many letters have to change to make one of the other.
fn apart(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let next = (corner + usize::from(x != *y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            corner = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Rect;

    fn line(text: &str) -> Vec<Word> {
        text.split_whitespace()
            .map(|word| (word.to_owned(), Rect::FULL))
            .collect()
    }

    fn covered(what: &[&str], names: &[&str], text: &str) -> Vec<String> {
        let what: Vec<String> = what.iter().map(|w| (*w).to_owned()).collect();
        let line = line(text);
        let found = Wanted::new(&what, names.iter().map(|n| (*n).to_owned())).in_line(&line);
        let mut said: Vec<String> = found.into_iter().map(|at| super::text(&line[at])).collect();
        said.dedup();
        said
    }

    #[test]
    fn names_are_found_in_what_a_page_says() {
        for (says, name) in [
            ("Maria Santos • 2nd", "Maria Santos"),
            ("What's on your mind, Paul D. Reyes [MOD]?", "Paul D. Reyes"),
            (
                "Personalize your invitation to Mark Anthony Cruz by adding a note.",
                "Mark Anthony Cruz",
            ),
            ("JOSEPH TAN", "JOSEPH TAN"),
            ("Syra Velasco · 3rd", "Syra Velasco"),
            ("Syra Mark Velasco", "Syra Mark Velasco"),
            ("By Maria Santos", "Maria Santos"),
            ("Syra Velasco @syra-velasco-4kQx2Z", "Syra Velasco"),
            ("Mark Anthony Cruz Community Manager", "Mark Anthony Cruz"),
            ("Maria dela Cruz", "Maria dela Cruz"),
            ("Juan de los Reyes posted", "Juan de los Reyes"),
            ("Anna-Lyn Reyes", "Anna-Lyn Reyes"),
        ] {
            assert_eq!(covered(&["names"], &[], says), [name], "{says}");
        }
        for none in [
            "Featured Posts",
            "Mark all as read",
            "Assignment Submission",
            "Grace period",
            "Mark de facto",
            "Sign-Up Forms",
            "Claude Code",
            "Al Automation Specialist",
            "",
        ] {
            assert!(covered(&["names"], &[], none).is_empty(), "{none}");
        }
    }

    #[test]
    fn a_name_without_a_known_first_name_is_offered_and_a_menu_is_not() {
        let lines = [
            line("Syra Velasco"),
            line("Featured Posts"),
            line("Maria Santos"),
            line("see Syra Velasco"),
            line("Mark"),
            line("Mark the day"),
            line("Members"),
            line("SV V."),
            line("SV G"),
            line("MJV."),
            line("FAQ"),
            line("RJ Tolentino"),
            line("J.R. Velasco"),
            line("Syra dela Paz"),
            line("UI Design"),
            line("TOP Deals"),
            line("NEW POST"),
        ];
        let maybe = maybe_names(lines.iter().map(Vec::as_slice));
        let maybe: Vec<_> = maybe.into_keys().collect();
        let offered = [
            "J.R. Velasco",
            "MJV",
            "Mark",
            "RJ Tolentino",
            "SV V",
            "Syra Velasco",
            "Syra dela Paz",
        ];
        assert_eq!(maybe, offered);
    }

    #[test]
    fn links_handles_addresses_and_numbers_are_told_from_words() {
        for (group, says, hit) in [
            (
                "links",
                "see https://www.example.com/in/maria-1a2b/ now",
                "https://www.example.com/in/maria-1a2b",
            ),
            ("links", "example.ph/shop", "example.ph/shop"),
            (
                "links",
                "to www.example.com/in/maria-santos-l a2b and on",
                "www.example.com/in/maria-santos-l a2b",
            ),
            (
                "links",
                "vvww.example.comftn/maria-santos- la2b",
                "vvww.example.comftn/maria-santos- la2b",
            ),
            ("handles", "@maria-santos- 7kQx said", "maria-santos- 7kQx"),
            ("handles", "Maria @maria-4kQx posted", "maria-4kQx"),
            (
                "emails",
                "to maria.s@example.com please",
                "maria.s@example.com",
            ),
            ("numbers", "call +63 917 555 0123 today", "63 917 555 0123"),
            ("numbers", "call og17 sss 0123 today", "og17 sss 0123"),
        ] {
            assert_eq!(covered(&[group], &[], says), [hit], "{says}");
        }
        for (group, none) in [
            ("links", "Version 6.3 is out. Try it"),
            ("handles", "@ 5 PM"),
            ("numbers", "7.3K Members, 2026 and 12,000"),
            ("numbers", "so is 2026 so 17"),
        ] {
            assert!(covered(&[group], &[], none).is_empty(), "{none}");
        }
    }

    #[test]
    fn a_text_is_found_misread_cut_off_and_inside_a_link() {
        let hides = |says: &str| covered(&["Maria Santos"], &[], says).len();
        for says in [
            "maria santos",
            "Mar1a Santos",
            "MariaSantos",
            "by Maria Sant",
            "ria Santos posted",
            "www.example.com/in/maria-santos-1a2b/",
        ] {
            assert_eq!(hides(says), 1, "{says}");
        }
        for says in ["Maria Clara", "Santos", "Mario Santiago", "marinate"] {
            assert_eq!(hides(says), 0, "{says}");
        }
    }

    #[test]
    fn a_short_name_is_found_as_it_is_misread() {
        for (name, says) in [
            ("RJ V", "RJU."),
            ("MJ C", "WC."),
            ("AJ T", "AIT."),
            ("TJ L", "T L"),
            ("RJ V", "RJ V."),
            ("LJ S", "US."),
            ("CJ B", "OB. Admin"),
            ("DJ P", "DJ P..3h"),
            ("DJ P", "DJP·12h"),
            ("Maria Santos", "Maria Santos·2d"),
        ] {
            assert_eq!(covered(&[name], &[], says).len(), 1, "{says}");
        }
        for (name, says) in [
            ("RJ V", "MJ V."),
            ("TJ L", "till"),
            ("AJ T", "KC M."),
            ("LJ S", "us"),
            ("DJ P", "DJ R..3h"),
        ] {
            assert!(covered(&[name], &[], says).is_empty(), "{says}");
        }
    }
}
