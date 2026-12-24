//! A script as a voice reads it: its language, the lines it is said in, and every number, date and
//! price as words, each still tied to the word the person typed.

use std::sync::LazyLock;

use regex::Regex;

/// The languages VeeCut's voices speak, by ISO 639-1 code.
pub(super) const LANGUAGES: [(&str, &str); 9] = [
    ("en", "English"),
    ("tl", "Filipino"),
    ("es", "Spanish"),
    ("id", "Indonesian"),
    ("hi", "Hindi"),
    ("pt", "Portuguese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
];

/// Small words that give a language away. Words two of these languages share are left out, except
/// between Filipino and Portuguese ("na"), where Filipino wins.
const FILIPINO: &[&str] = &[
    "ako",
    "akin",
    "aking",
    "alam",
    "amin",
    "ang",
    "ano",
    "anong",
    "atin",
    "ating",
    "ay",
    "ba",
    "bago",
    "bakit",
    "basta",
    "bawat",
    "daw",
    "din",
    "dito",
    "diyan",
    "doon",
    "dun",
    "gusto",
    "habang",
    "hanggang",
    "hindi",
    "huwag",
    "ikaw",
    "ito",
    "itong",
    "iyan",
    "iyo",
    "iyong",
    "iyon",
    "ka",
    "kahit",
    "kailangan",
    "kami",
    "kamusta",
    "kang",
    "kapag",
    "kasi",
    "kaya",
    "kayo",
    "kayong",
    "ko",
    "kong",
    "kumusta",
    "kung",
    "lang",
    "lamang",
    "lahat",
    "magandang",
    "mga",
    "mo",
    "mong",
    "muna",
    "na",
    "naman",
    "namin",
    "natin",
    "ng",
    "ngayon",
    "ni",
    "nila",
    "ninyo",
    "nito",
    "niya",
    "niyo",
    "nung",
    "nyo",
    "opo",
    "pa",
    "paano",
    "pag",
    "pala",
    "pang",
    "pati",
    "po",
    "pwede",
    "puwede",
    "raw",
    "rin",
    "sa",
    "saan",
    "salamat",
    "sana",
    "si",
    "sige",
    "sila",
    "sino",
    "siya",
    "sobrang",
    "talaga",
    "tapos",
    "tara",
    "tayo",
    "tayong",
    "to",
    "tong",
    "tungkol",
    "wala",
    "walang",
    "yan",
    "yun",
    "yung",
];
const ENGLISH: &[&str] = &[
    "a", "about", "all", "an", "and", "are", "be", "because", "but", "can", "do", "don't", "for",
    "from", "get", "guys", "has", "have", "here", "how", "i", "i'm", "if", "in", "is", "it",
    "it's", "just", "let's", "like", "make", "my", "not", "of", "on", "or", "our", "out", "so",
    "that", "the", "their", "them", "then", "there", "they", "this", "to", "today", "up", "was",
    "we", "what", "when", "where", "who", "why", "will", "with", "you", "your",
];
const SPANISH: &[&str] = &[
    "con", "del", "el", "ella", "en", "es", "esta", "está", "este", "esto", "hay", "la", "las",
    "los", "más", "muy", "pero", "por", "que", "qué", "son", "su", "tu", "una", "un", "y", "ya",
];
const PORTUGUESE: &[&str] = &[
    "com", "da", "das", "do", "dos", "e", "ela", "ele", "em", "essa", "esse", "está", "eu", "isso",
    "mais", "mas", "muito", "não", "os", "ou", "para", "por", "que", "são", "sua", "seu", "um",
    "uma", "você",
];
const INDONESIAN: &[&str] = &[
    "ada", "adalah", "akan", "apa", "atau", "bisa", "banget", "dan", "dari", "dengan", "di", "ini",
    "itu", "jangan", "juga", "kamu", "karena", "ke", "kita", "lebih", "mereka", "pada", "sangat",
    "saya", "sudah", "tidak", "untuk", "yang",
];

/// The language a script is in, `tl` for Filipino and Taglish. English when nothing says otherwise.
pub(super) fn language(text: &str) -> &'static str {
    let has = |range: std::ops::RangeInclusive<char>| text.chars().any(|c| range.contains(&c));
    if has('가'..='힣') {
        return "ko";
    }
    if has('ぁ'..='ヿ') {
        return "ja";
    }
    if has('一'..='鿿') {
        return "zh";
    }
    if has('ऀ'..='ॿ') {
        return "hi";
    }
    let words: Vec<String> = text.split_whitespace().map(plain).collect();
    let count = |list: &[&str]| words.iter().filter(|w| list.contains(&w.as_str())).count();
    let english = count(ENGLISH);
    // "to" is both the English word and the short form of "ito".
    let filipino = count(FILIPINO) - words.iter().filter(|w| *w == "to").count();
    // Taglish is mostly English words around Filipino ones, so two of those decide.
    if filipino >= 2 || (filipino == 1 && english == 0) {
        let (spanish, portuguese) = (count(SPANISH), count(PORTUGUESE));
        if filipino * 2 >= spanish.max(portuguese) {
            return "tl";
        }
    }
    [
        ("es", count(SPANISH)),
        ("pt", count(PORTUGUESE)),
        ("id", count(INDONESIAN)),
    ]
    .into_iter()
    .rev()
    .max_by_key(|(_, n)| *n)
    .filter(|(_, n)| *n > english)
    .map_or("en", |(code, _)| code)
}

/// Whether a Filipino script mixes in English.
fn taglish<'a>(words: impl IntoIterator<Item = &'a String>) -> bool {
    words.into_iter().map(|w| plain(w)).any(|w| {
        w != "to" && w != "a" && ENGLISH.contains(&w.as_str())
            // Letters Filipino words do not have.
            || w.contains(['c', 'f', 'j', 'q', 'v', 'x', 'z'])
    })
}

/// A word in lower case without the punctuation around it, "'yung" as "yung".
fn plain(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .replace('’', "'")
        .to_lowercase()
}

/// One typed word and how it sounds, which may be several words, or none.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Word {
    pub typed: String,
    pub spoken: String,
}

/// Words said in one go, then a pause in seconds.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub words: Vec<Word>,
    pub pause: f64,
    /// The language its numbers are said in.
    rules: &'static str,
}

impl Line {
    /// The line as typed.
    pub(super) fn typed(&self) -> String {
        join(self.words.iter().map(|w| w.typed.as_str()))
    }

    /// The line as words only, for a voice that cannot read numbers.
    pub(super) fn spoken(&self) -> String {
        let mut text = join(self.words.iter().map(|w| w.spoken.as_str()));
        // A line without an end mark can stop in the middle of its last word.
        if !text.ends_with(END) && !text.ends_with(['。', '।', '！', '？']) {
            text = text
                .trim_end_matches([',', ';', ':', '、', '，'])
                .to_string()
                + ".";
        }
        text
    }

    /// A word somebody heard in this line, its digits as the words they stand for.
    pub(super) fn spell_out(&self, word: &str) -> String {
        if word.contains(|c: char| c.is_ascii_digit() || "%₱$&".contains(c)) {
            normalize(&[word.to_string()], self.rules, false).join(" ")
        } else {
            word.to_string()
        }
    }
}

fn join<'a>(words: impl Iterator<Item = &'a str>) -> String {
    words
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// How a voice wants its script cut up.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cut {
    /// The most bytes of one line.
    pub longest: usize,
    /// Keep a paragraph together instead of cutting it at each sentence.
    pub whole: bool,
}

/// Silence after a sentence, before an empty line, and where a long sentence had to be cut.
const SENTENCE: f64 = 0.35;
const PARAGRAPH: f64 = 0.6;
const BREATH: f64 = 0.12;

/// The script as lines to say. A line break ends a sentence, and an empty line a paragraph.
pub(super) fn lines(text: &str, language: &'static str, cut: Cut) -> Vec<Line> {
    let paragraphs: Vec<Vec<String>> = text.lines().map(typed).collect();
    // Most Filipino scripts mix in English, and then say their numbers in English: nobody says
    // "isang libo limang daang piso" next to "so today, i-try natin".
    let mixed = language == "tl" && taglish(paragraphs.iter().flatten());
    let rules = if mixed { "en" } else { language };
    let mut out: Vec<Line> = Vec::new();
    for words in &paragraphs {
        if words.is_empty()
            && let Some(last) = out.last_mut()
        {
            last.pause = PARAGRAPH;
        }
        for sentence in sentences(words, cut) {
            let line = Line {
                words: read_aloud(sentence, rules, mixed),
                pause: SENTENCE,
                rules,
            };
            split_long(line, cut.longest, &mut out);
        }
    }
    if let Some(last) = out.last_mut() {
        last.pause = 0.0;
    }
    out
}

/// The words of a paragraph as captions show them: no Markdown, and signs that are no words (a
/// dash, an emoji) stay on the word before them.
fn typed(paragraph: &str) -> Vec<String> {
    let mut body = paragraph.trim();
    for mark in ["- ", "* ", "• ", "> "] {
        body = body.strip_prefix(mark).unwrap_or(body).trim_start();
    }
    let heading = body.trim_start_matches('#');
    if heading.starts_with(' ') {
        body = heading.trim_start();
    }
    let mut words: Vec<String> = Vec::new();
    let mut before = String::new();
    for token in body.split_whitespace().flat_map(clauses) {
        let token = token
            .replace("**", "")
            .trim_matches(['*', '_', '`'])
            .to_string();
        if token.is_empty() {
            continue;
        }
        if token.contains(|c: char| c.is_alphanumeric() || "&%+=@".contains(c)) {
            words.push(if before.is_empty() {
                token
            } else {
                format!("{} {token}", std::mem::take(&mut before))
            });
        } else if let Some(last) = words.last_mut() {
            last.push(' ');
            last.push_str(&token);
        } else {
            before = token;
        }
    }
    words
}

/// Chinese and Japanese put no spaces between words, so a caption shows a clause at a time, and at
/// most twelve characters of it. Any other token stays whole.
fn clauses(token: &str) -> Vec<&str> {
    const LONGEST: usize = 12;
    let dense = |c: char| matches!(c, 'ぁ'..='ヿ' | '一'..='鿿');
    if !token.contains(dense) {
        return vec![token];
    }
    let mut out = Vec::new();
    for clause in token.split_inclusive(['。', '！', '？', '、', '，', '；', '：']) {
        let marks: Vec<usize> = clause.char_indices().map(|(i, _)| i).collect();
        let parts = marks.len().div_ceil(LONGEST);
        let at = |k: usize| {
            marks
                .get(marks.len() * k / parts)
                .copied()
                .unwrap_or(clause.len())
        };
        out.extend((0..parts).map(|k| &clause[at(k)..at(k + 1)]));
    }
    out
}

const END: [char; 4] = ['.', '!', '?', '…'];

/// Whether a sentence ends with this typed word.
fn ends(word: &str) -> bool {
    const SHORT: &[&str] = &[
        "mr", "mrs", "ms", "dr", "dra", "st", "sta", "sto", "jr", "sr", "vs", "no", "prof", "atty",
        "engr", "gov", "sen", "rep", "gen", "brgy", "ave", "etc", "e.g", "i.e", "a.k.a", "bb",
        "gng",
    ];
    // An emoji or a dash after the end mark was joined to the word.
    let word = word.trim_end_matches(|c: char| {
        !c.is_alphanumeric() && !END.contains(&c) && !"。।！？".contains(c)
    });
    if word.ends_with(['。', '।', '！', '？', '!', '?', '…']) {
        return true;
    }
    let Some(body) = word.strip_suffix('.') else {
        return false;
    };
    let body = body.trim_start_matches(|c: char| !c.is_alphanumeric());
    // An initial ("J."), initials ("J.P.") and a list number ("1.").
    let initials = body.split('.').all(|part| part.chars().count() == 1);
    let number = body.chars().all(|c| c.is_ascii_digit()) && body.len() <= 2;
    !initials && !number && !SHORT.contains(&body.to_lowercase().as_str())
}

/// The sentences of a paragraph, or as much of it as fits when it stays whole. A very short one is
/// said together with the next: voices are least sure of themselves with a word or two.
fn sentences(words: &[String], cut: Cut) -> Vec<&[String]> {
    const SHORT: usize = 3;
    let fits = |from: usize, to: usize| {
        words[from..to].iter().map(|w| w.len() + 1).sum::<usize>() <= cut.longest
    };
    let stops: Vec<usize> = (1..=words.len())
        .filter(|&to| to == words.len() || ends(&words[to - 1]))
        .collect();
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut from = 0;
    for (i, &to) in stops.iter().enumerate() {
        let short = to - from < SHORT;
        if (cut.whole || short) && stops.get(i + 1).is_some_and(|&next| fits(from, next)) {
            continue;
        }
        match out.last_mut() {
            Some(last) if short && fits(last.0, to) => last.1 = to,
            _ => out.push((from, to)),
        }
        from = to;
    }
    out.into_iter().map(|(from, to)| &words[from..to]).collect()
}

/// Cuts a line that is too long to say in one go in two, near its middle and at a comma when it has
/// one, until every part fits.
fn split_long(mut line: Line, longest: usize, out: &mut Vec<Line>) {
    let total: usize = line.words.iter().map(|w| w.spoken.len() + 1).sum();
    if total <= longest || line.words.len() < 2 {
        out.push(line);
        return;
    }
    let mut before = 0;
    let at = (1..line.words.len())
        .min_by_key(|&i| {
            let word = &line.words[i - 1];
            before += word.spoken.len() + 1;
            let comma = word.typed.ends_with([',', ';', ':', '、', '，', '–', '—']);
            // Anywhere in the middle half, a comma beats a word break.
            let off = before.abs_diff(total / 2);
            (!(comma && off <= total / 4), off)
        })
        .expect("it has two words");
    let rest = Line {
        words: line.words.split_off(at),
        ..line
    };
    line.pause = BREATH;
    split_long(line, longest, out);
    split_long(rest, longest, out);
}

/// What the normaliser keeps as it is.
const KEEP: (char, char) = ('\u{E000}', '\u{E001}');

/// The words of a sentence with how each is said, by the `rules` of a language. `mixed` is Filipino
/// that says its numbers in English.
fn read_aloud(typed: &[String], rules: &str, mixed: bool) -> Vec<Word> {
    let clean = |word: &str| {
        let mut said: String = word
            .chars()
            .filter(|c| !"\"“”()[]{}<>|\\^~".contains(*c))
            .map(|c| if c == '’' { '\'' } else { c })
            .filter(|c| c.is_ascii() || c.is_alphanumeric() || mark(*c))
            .collect();
        // A dash of its own is a pause.
        if let Some(body) = said.trim_end().strip_suffix(['-', '–', '—'])
            && body.ends_with(' ')
        {
            said = format!("{},", body.trim_end().trim_end_matches(','));
        }
        said.trim().to_string()
    };
    let shouted = {
        let caps = |w: &&String| w.chars().filter(|c| c.is_alphabetic()).count() > 1 && all_caps(w);
        typed.len() >= 3 && typed.iter().filter(caps).count() * 5 >= typed.len() * 3
    };
    let words: Vec<String> = typed
        .iter()
        .map(|word| {
            let said = clean(word);
            let small = plain(&said);
            let known = FILIPINO.contains(&small.as_str()) || ENGLISH.contains(&small.as_str());
            // A voice spells a short word in capitals: "A-N-G". FB and JP should be, and the P of
            // P500 is a peso.
            let letters = small.chars().all(|c| !c.is_ascii_digit());
            let shout = shouted || known || small.chars().count() >= 5;
            if all_caps(&said) && letters && small != "i" && shout {
                said.to_lowercase()
            } else {
                said
            }
        })
        .collect();
    let said = normalize(&words, rules, mixed);
    // One word at a time, to know how many spoken words each typed one became.
    let alone = |word: &String| normalize(std::slice::from_ref(word), rules, mixed).len();
    let spoken = share(&words, &said, &alone);
    typed
        .iter()
        .zip(spoken)
        .map(|(typed, spoken)| Word {
            typed: typed.clone(),
            spoken,
        })
        .collect()
}

/// Punctuation outside ASCII that a voice pauses at or reads with.
fn mark(c: char) -> bool {
    "…–—₱€£¥₹°।。！？、，；：¿¡".contains(c)
        || matches!(c, '\u{0900}'..='\u{097F}' | '\u{0300}'..='\u{036F}')
}

fn all_caps(word: &str) -> bool {
    word.contains(char::is_alphabetic) && !word.contains(char::is_lowercase)
}

/// The spoken words of a sentence.
fn normalize(words: &[String], rules: &str, mixed: bool) -> Vec<String> {
    let mut text = join(words.iter().map(String::as_str));
    if rules == "en" || rules == "tl" {
        text = pesos(&text, rules);
    }
    if rules == "tl" {
        text = years(&text);
    }
    if mixed {
        // The English rules take "1 pa" for a pascal, so Filipino words are kept out of them.
        text = join(text.split_whitespace().collect::<Vec<_>>().iter().copied())
            .split(' ')
            .map(|word| {
                if FILIPINO.contains(&plain(word).as_str()) && plain(word) != "to" {
                    format!("{}{word}{}", KEEP.0, KEEP.1)
                } else {
                    word.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    zyphra_textnorm::normalize(&text, rules)
        .replace([KEEP.0, KEEP.1], "")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Peso amounts the way the rules can read them: "₱1,500.50" as "1,500 pesos and 50 centavos" in
/// English, and "P1,500" and "PHP 1,500" as "₱1,500" in Filipino.
fn pesos(text: &str, rules: &str) -> String {
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"((?:₱|\bP)\s?\d[\d,]*)\s?[-–]\s?(?:₱|P)?(\d)").expect("valid regex")
    });
    static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
        let sign = r"(?:(?:₱|\b(?:PHP|Php|php))\s?(\d[\d,]*)|\bP(\d[\d,]+))";
        let after = r"(\d[\d,]*)(?:\.(\d{1,2}))?\s?(?:PHP|Php|php)\b";
        Regex::new(&format!(
            r"{sign}(?:\.(\d{{1,2}}))?(?:\s?(k|K|M|thousand|million|billion))?\b|\b{after}"
        ))
        .expect("valid regex")
    });
    let text = RANGE.replace_all(text, "$1 to ₱$2");
    AMOUNT
        .replace_all(&text, |found: &regex::Captures| {
            let group = |i: usize| found.get(i).map(|m| m.as_str());
            let whole = group(1).or(group(2)).or(group(5)).unwrap_or("0");
            // The comma after "₱1,500, tapos" belongs to the sentence.
            let (whole, tail) = match whole.strip_suffix(',') {
                Some(whole) => (whole, ","),
                None => (whole, ""),
            };
            let cents = group(3).or(group(6));
            let scale = match group(4) {
                Some("k" | "K") => " thousand",
                Some("M") => " million",
                Some("thousand") => " thousand",
                Some("million") => " million",
                Some("billion") => " billion",
                _ => "",
            };
            if rules == "tl" && scale.is_empty() {
                let cents = cents.map(|c| format!(".{c}")).unwrap_or_default();
                return format!("₱{whole}{cents}{tail}");
            }
            let unit = if whole == "1" && scale.is_empty() {
                "peso"
            } else {
                "pesos"
            };
            match cents {
                Some(cents) if !scale.is_empty() => format!("{whole}.{cents}{scale} {unit}{tail}"),
                Some(cents) if cents.trim_matches('0').is_empty() => {
                    format!("{whole} {unit}{tail}")
                }
                Some(cents) => format!("{whole} {unit} and {cents} centavos{tail}"),
                None => format!("{whole}{scale} {unit}{tail}"),
            }
        })
        .into_owned()
}

/// Years in English, "nineteen seventy two", as people say them in Filipino too.
fn years(text: &str) -> String {
    static YEAR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:18|19|20)\d\d\b").expect("valid regex"));
    YEAR.replace_all(text, |found: &regex::Captures| {
        let year = found.get(0).expect("the whole match");
        let before = text[..year.start()].chars().next_back();
        let mut after = text[year.end()..].chars();
        // Part of a longer number, a price or a date in digits.
        let joined = |c: Option<char>| c.is_some_and(|c| "₱.,/-–:%".contains(c));
        let goes_on = joined(after.next()) && after.next().is_some_and(|c| c.is_ascii_digit());
        let counts = ["pes", "pis"].iter().any(|unit| {
            text[year.end()..]
                .trim_start()
                .to_lowercase()
                .starts_with(unit)
        });
        if joined(before) || goes_on || counts {
            year.as_str().to_string()
        } else {
            zyphra_textnorm::normalize(year.as_str(), "en")
        }
    })
    .into_owned()
}

/// Shares the spoken words out over the typed ones: words that stayed as they are match up, and
/// what was read out between them ("12/25/2026") goes to the typed words in that place.
fn share(typed: &[String], said: &[String], alone: &dyn Fn(&String) -> usize) -> Vec<String> {
    let key = |word: &String| -> String {
        word.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (a, b): (Vec<String>, Vec<String>) = (
        typed.iter().map(key).collect(),
        said.iter().map(key).collect(),
    );
    let same = |i: usize, j: usize| !a[i].is_empty() && a[i] == b[j];
    // Longest common run of words, from the end so the walk below goes forward.
    let mut best = vec![vec![0u16; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            best[i][j] = if same(i, j) {
                best[i + 1][j + 1] + 1
            } else {
                best[i + 1][j].max(best[i][j + 1])
            };
        }
    }
    let mut out = vec![String::new(); typed.len()];
    let (mut i, mut j) = (0, 0);
    // Where the words nobody matched yet begin.
    let mut open = (0, 0);
    while i < a.len() && j < b.len() {
        if same(i, j) && best[i][j] == best[i + 1][j + 1] + 1 {
            between(typed, said, open, (i, j), alone, &mut out);
            // The typed spelling: the rules turn "pa" into "PA".
            out[i] = typed[i].clone();
            (i, j) = (i + 1, j + 1);
            open = (i, j);
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    between(typed, said, open, (a.len(), b.len()), alone, &mut out);
    out
}

/// The typed words `from.0..to.0` were read out as the spoken words `from.1..to.1`.
fn between(
    typed: &[String],
    said: &[String],
    from: (usize, usize),
    to: (usize, usize),
    alone: &dyn Fn(&String) -> usize,
    out: &mut [String],
) {
    let (count, spoken) = (to.0 - from.0, &said[from.1..to.1]);
    if spoken.is_empty() {
        return;
    }
    if count == 0 {
        // Nothing typed stands here; the word before says it too.
        let at = from.0.saturating_sub(1);
        if let Some(word) = out.get_mut(at) {
            *word = join([word.as_str(), &spoken.join(" ")].into_iter());
        }
        return;
    }
    let mut sizes: Vec<usize> = typed[from.0..to.0].iter().map(alone).collect();
    if sizes.iter().sum::<usize>() != spoken.len() {
        // Even shares: a date in three words is close enough for a caption.
        sizes = (0..count)
            .map(|k| spoken.len() * (k + 1) / count - spoken.len() * k / count)
            .collect();
    }
    let mut at = 0;
    for (k, size) in sizes.into_iter().enumerate() {
        out[from.0 + k] = spoken[at..at + size].join(" ");
        at += size;
    }
}

/// The line for a voice that learned Filipino from its spelling. Before an English verb it reads
/// the "i-" of "i-download" as the English letter; written "ee" it says the Filipino sound.
pub(super) fn respell(line: &str, language: &str) -> String {
    if language != "tl" {
        return line.to_string();
    }
    line.split(' ')
        .map(|word| {
            word.strip_prefix(['i', 'I'])
                .filter(|rest| {
                    rest.strip_prefix('-')
                        .is_some_and(|r| r.starts_with(char::is_alphabetic))
                })
                .map_or_else(|| word.to_string(), |rest| format!("ee{rest}"))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: Cut = Cut {
        longest: 220,
        whole: false,
    };

    fn spoken(text: &str) -> Vec<String> {
        lines(text, language(text), LOCAL)
            .iter()
            .map(Line::spoken)
            .collect()
    }

    fn pairs(text: &str) -> Vec<(String, String)> {
        lines(text, language(text), LOCAL)
            .into_iter()
            .flat_map(|line| line.words)
            .map(|w| (w.typed, w.spoken))
            .collect()
    }

    #[test]
    fn a_script_shows_its_language() {
        for (text, want) in [
            ("The quick brown fox jumps over the lazy dog.", "en"),
            ("Veecut!", "en"),
            ("Kumusta kayo?", "tl"),
            (
                "Hey guys, so today i-try natin yung bagong app, and it's free.",
                "tl",
            ),
            ("Ang Lee is a director from Taiwan.", "en"),
            ("Hoy vamos a editar un video con el teléfono.", "es"),
            (
                "Hoje vamos editar um vídeo e não custa nada para você.",
                "pt",
            ),
            (
                "Aplikasi ini gratis dan bisa dipakai untuk semua orang.",
                "id",
            ),
            ("今日は動画を編集します。", "ja"),
            ("今天我们来剪辑视频。", "zh"),
            ("오늘은 영상을 편집합니다.", "ko"),
            ("आज हम वीडियो एडिट करेंगे।", "hi"),
        ] {
            assert_eq!(language(text), want, "{text}");
        }
    }

    #[test]
    fn numbers_dates_and_pesos_are_said_in_the_language_of_the_line() {
        assert_eq!(
            spoken("Hey guys, ₱1,500 lang 'to until 12/25/2026, tapos 50% off pa!"),
            [
                "Hey guys, one thousand five hundred pesos lang 'to until december twenty fifth twenty twenty six, tapos fifty percent off pa!"
            ]
        );
        assert_eq!(
            spoken("Dalawa lang ang tinda niya, at ₱1,500 ang isa."),
            ["Dalawa lang ang tinda niya, at isang libo limang daang piso ang isa."]
        );
        // A year is said in English all the same, and one English word anywhere in the script
        // makes it Taglish.
        assert_eq!(
            spoken("Noong 1972 pa ito, at 3 araw lang. Binili niya ng 2,000 piso."),
            [
                "Noong nineteen seventy two pa ito, at tatlong araw lang.",
                "Binili niya ng dalawang libong piso."
            ]
        );
        assert_eq!(
            spoken("Mahal ang cellphone. Umabot ng 3 buwan bago niya nakuha."),
            [
                "Mahal ang cellphone.",
                "Umabot ng three buwan bago niya nakuha."
            ]
        );
        assert_eq!(
            spoken("It costs PHP 250.50 or P1,000-P2,000 with the case."),
            [
                "It costs two hundred and fifty pesos and fifty centavos or one thousand pesos to two thousand pesos with the case."
            ]
        );
        // The English rules would say "one pascal".
        assert_eq!(
            spoken("No. 1 pa rin ang video niya sa YouTube."),
            ["number one pa rin ang video niya sa YouTube."]
        );
        assert_eq!(
            spoken("Meron akong 10k followers & 1st place kami."),
            ["Meron akong ten thousand followers and first place kami."]
        );
    }

    #[test]
    fn every_typed_word_keeps_its_own_sound() {
        let pairs = pairs("Hey, on Dec. 25, 2026 it's ₱1,500 — not 2 😀 “promise”!");
        let typed: Vec<&str> = pairs.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(
            typed,
            [
                "Hey,",
                "on",
                "Dec.",
                "25,",
                "2026",
                "it's",
                "₱1,500 —",
                "not",
                "2 😀",
                "“promise”!"
            ]
        );
        let said = |k: usize| pairs[k].1.as_str();
        assert_eq!(said(6), "one thousand five hundred pesos,");
        assert_eq!((said(8), said(9)), ("two", "promise!"));
        assert!(said(2).starts_with("December"), "{pairs:?}");
        assert!(!said(3).is_empty() && said(4).ends_with("six"), "{pairs:?}");
        // An emoji is shown and not said.
        assert!(pairs.iter().all(|p| !p.1.contains("emoji")), "{pairs:?}");
    }

    #[test]
    fn a_script_becomes_sentences_with_pauses_between_them() {
        let text = "# My video\n\nSi Dr. Cruz at J.P. Santos ay nandito na. Grabe! Ang bilis nito, 'di ba?\n- Isa pang linya ng script ko";
        let lines = lines(text, "tl", LOCAL);
        let typed: Vec<String> = lines.iter().map(Line::typed).collect();
        assert_eq!(
            typed,
            [
                "My video",
                "Si Dr. Cruz at J.P. Santos ay nandito na.",
                "Grabe! Ang bilis nito, 'di ba?",
                "Isa pang linya ng script ko"
            ]
        );
        let pauses: Vec<f64> = lines.iter().map(|l| l.pause).collect();
        assert_eq!(pauses, [PARAGRAPH, SENTENCE, SENTENCE, 0.0]);
        // Without an end mark the last word can be cut off.
        assert!(lines[3].spoken().ends_with("script ko."));
    }

    #[test]
    fn a_long_sentence_is_cut_at_a_comma_near_its_middle() {
        let part = "kahit madalas siyang pagtawanan ng mga kaklase niya sa eskwela";
        let text = format!("{part}, {part}, {part}, {part}, {part}, {part}.");
        let lines = lines(&text, "tl", LOCAL);
        assert!(lines.len() >= 2, "{lines:?}");
        assert!(lines.iter().all(|l| l.spoken().len() <= 220));
        for line in &lines[..lines.len() - 1] {
            assert!(line.typed().ends_with(','), "{}", line.typed());
            assert_eq!(line.pause, BREATH);
        }
        assert_eq!(
            join(
                lines
                    .iter()
                    .map(Line::typed)
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
            ),
            text
        );
        // No comma and no space either: it still ends.
        let word = "a".repeat(500);
        assert_eq!(super::lines(&word, "en", LOCAL).len(), 1);
    }

    #[test]
    fn a_paid_voice_gets_whole_paragraphs() {
        let whole = Cut {
            longest: 60,
            whole: true,
        };
        let got = lines(
            "One little line here. Two little lines here. Three little lines here.\nAnd a new one.",
            "en",
            whole,
        );
        let typed: Vec<String> = got.iter().map(Line::typed).collect();
        assert_eq!(
            typed,
            [
                "One little line here. Two little lines here.",
                "Three little lines here.",
                "And a new one."
            ]
        );
    }

    #[test]
    fn shouting_is_not_spelled_out_and_short_names_are() {
        assert_eq!(
            spoken("ITO ANG PINAKAMAGANDANG EDITOR NGAYON"),
            ["ito ang pinakamagandang editor ngayon."]
        );
        assert_eq!(
            spoken("ANG ganda ng FB page ni JP."),
            ["ang ganda ng FB page ni JP."]
        );
    }

    #[test]
    fn the_filipino_prefix_is_not_the_english_letter() {
        assert_eq!(
            respell("I-download mo, tapos i-try mo. I am in.", "tl"),
            "ee-download mo, tapos ee-try mo. I am in."
        );
        assert_eq!(respell("i-Phone case", "en"), "i-Phone case");
    }

    #[test]
    fn chinese_and_japanese_are_shown_a_clause_at_a_time() {
        let words = typed("今日は新しい動画編集アプリを紹介します。とても簡単です！");
        assert_eq!(
            words.concat(),
            "今日は新しい動画編集アプリを紹介します。とても簡単です！"
        );
        assert!(words.iter().all(|w| w.chars().count() <= 12), "{words:?}");
        assert_eq!(
            lines("今日は晴れです。とても暑いです。", "ja", LOCAL).len(),
            1
        );
    }
}
