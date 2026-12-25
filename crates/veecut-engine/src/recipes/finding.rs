//! Free pictures for what is said: which moments get one, the searches for them, and which of the
//! answers fit. Only words of the script go out, and only when somebody asked for pictures.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use serde_json::json;

use super::speech::lay_explainer_visuals;
use super::subjects::{Kind, Story, Subject, Topic, akin, is_food, singular};
use super::{EditReport, ExplainerMotion, count, documentary};
use crate::fix::Fix;
use crate::footage::wikipedia::{self, Article};
use crate::footage::{self, Candidate, MediaKind, Provider, SearchOptions, SearchResult};
use crate::ops::{self, Op};
use crate::project::{AssetKind, AssetRole, Project, TrackKind};
use crate::transcript::{Transcript, TranscriptWord};
use crate::workspace::Workspace;

/// At most this many searches for one video, so that a long one does not flood the free sites.
const SEARCHES: usize = 24;
/// A site with so many failures in a row is not asked any more.
const OUT: u8 = 3;
/// How often, and after how long a pause, to try again when the connection is gone for a moment.
const TRIES: u32 = 3;
const PAUSE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 2 });
/// Answers asked of each site. The most Openverse gives without an account.
const ANSWERS: usize = 20;

/// Title words that keep a result out of an automatic edit whatever the search was (matched at
/// the start of a title word). The user can still find and add anything by hand.
const UNSAFE: &[&str] = &[
    "molest", "abuse", "rape", "porn", "nude", "naked", "sexual", "murder", "suicide", "corpse",
    "behead", "tortur", "massacre", "genocide", "lynch",
];

/// Pictures full of words, and pictures of an occasion instead of the thing.
const UNFIT: &str = "logo icon map locator chart graph diagram infographic statistics ownership slide \
    presentation screenshot poster leaflet brochure flyer pamphlet stamp seal flag patch plaque \
    award prize winner ceremony conference wikimania workshop lecture seminar cover sign signage \
    advertisement patent font alphabet manuscript coat emblem svg pdf governor mayor senator politician \
    election campaign elect member signature montage collage briefing graphics";

/// Words of museums and old places. Somebody who speaks of a bowl means one from the kitchen.
const OLD: &str = "museum century ancient antique roman medieval dynasty tomb excavation \
    archaeological archaeology neolithic egyptian greek ottoman victorian heritage geograph";

/// Little words of other languages. "Course en sacs" has the word "course" in it and is a sack race.
const FOREIGN: &str = "en des du de la le les une sur dans der das und ein eine mit von zur el los \
    las del por con il della delle nel het een och med";

/// A stretch of the video and what a picture there would show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub from: f64,
    pub to: f64,
    pub subject: Subject,
    /// What is said while it shows.
    pub near: Vec<String>,
}

/// How pictures share the time with what is there without them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Share {
    /// None earlier than this.
    pub after: f64,
    /// The longest one stays.
    pub stays: f64,
    /// Seconds without one between two sentences.
    pub apart: f64,
}

impl Share {
    /// Words on a background give way whenever there is something to see.
    pub const WORDS: Share = Share {
        after: 0.0,
        stays: 4.5,
        apart: 0.0,
    };
    /// Whoever talks stays the main thing.
    pub const SPEAKER: Share = Share {
        after: 3.0,
        stays: 2.5,
        apart: 3.0,
    };
}

/// A picture is up at least this long. "Keys, wallet, earphones" is three.
const SHORTEST: f64 = 0.5;

/// The words of an edit as they play.
pub(super) fn timeline(transcript: &Transcript, p: &Project) -> Transcript {
    let words = transcript.placed_words(p).into_iter();
    Transcript {
        words: words
            .map(|word| TranscriptWord {
                text: word.text,
                start: word.timeline_start,
                end: word.timeline_end,
                confidence: None,
            })
            .collect(),
        ..transcript.clone()
    }
}

/// Everything that is said, for reading it as one text.
pub(super) fn story(said: &Transcript) -> Story {
    let words: Vec<&str> = said.words.iter().map(|word| word.text.as_str()).collect();
    Story::of(&words)
}

/// The moments of `said`, which plays until `total`, that a picture could show. The first thing a
/// sentence names shows from its start, the next from its own word on. A sentence that names nothing
/// shows what all of it is about, when any picture of that suits.
pub(crate) fn places(story: &Story, said: &Transcript, total: f64, share: Share) -> Vec<Place> {
    /// How long a sentence may wait for what it is about.
    const WAITS: f64 = 1.4;
    /// The picture is there just before its word.
    const LEAD: f64 = 0.08;
    let mut found = story.subjects.iter().cloned().peekable();
    let about = story.about.as_ref().filter(|_| story.wide());
    let sentences = said.sentences();
    let mut out: Vec<Place> = Vec::new();
    for (n, sentence) in sentences.iter().enumerate() {
        let start = if n == 0 { 0.0 } else { sentence.start };
        let end = sentences.get(n + 1).map_or(total, |next| next.start);
        let mut own: Vec<(f64, Subject)> = Vec::new();
        let calls = story.calls(sentence.first, sentence.end_word);
        while let Some(subject) = found.next_if(|subject| subject.word < sentence.end_word) {
            // "Share this with a friend" shows no friend.
            if calls && subject.kind == Kind::Plain {
                continue;
            }
            let at = said.words[subject.word].start;
            let from = if own.is_empty() && at - start <= WAITS {
                start
            } else {
                (at - LEAD).max(start)
            };
            // Of two that follow too fast, the one that is easier to find.
            match own.last_mut() {
                Some(last) if from - last.0 < SHORTEST => {
                    if subject.score > last.1.score {
                        last.1 = subject;
                    }
                }
                _ if end - from < SHORTEST => {}
                _ => own.push((from, subject)),
            }
        }
        if let Some(about) = about.filter(|_| own.is_empty() && end - start >= 2.0 * SHORTEST)
            && !calls
        {
            own.push((start, about.clone()));
        }
        let near = story.near(sentence.first, sentence.end_word);
        let ends: Vec<f64> = (own.iter().skip(1).map(|next| next.0))
            .chain([end])
            .collect();
        for ((from, subject), until) in own.into_iter().zip(ends) {
            let close = |last: &Place| last.to + share.apart > from + 1e-6;
            if from + 1e-6 < share.after || share.apart > 0.0 && out.last().is_some_and(close) {
                continue;
            }
            let to = if until - from <= share.stays + 1.0 && share.apart == 0.0 {
                until
            } else {
                until.min(from + share.stays)
            };
            out.push(Place {
                from,
                to,
                subject,
                near: near.clone(),
            });
        }
    }
    out
}

/// Whether an error says that this computer had no connection for a moment.
fn gone(error: &anyhow::Error) -> bool {
    let error = format!("{error:#}");
    error.contains("could not reach") || error.contains("was interrupted")
}

/// Whether an error says that a site took too long.
fn slow(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("did not answer in time")
}

/// Whether a file may be used without asking, and is large enough.
fn usable(c: &Candidate) -> bool {
    !c.flag && (c.width == 0 || c.width.min(c.height) >= 480)
}

fn split(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect()
}

fn listed(list: &str, word: &str) -> bool {
    let word = singular(word);
    list.split_ascii_whitespace().any(|known| known == word)
}

/// How badly a file that a search found suits `subject`, or nothing when it is not sure that it
/// does. `asked` is what was searched for and `context` what the whole video speaks of.
fn fits(
    c: &Candidate,
    subject: &Subject,
    asked: &str,
    context: &[String],
    upright: bool,
    film: bool,
) -> Option<i32> {
    let title = split(&c.title);
    let about = split(&c.about);
    let has = |words: &[String], wanted: &str| {
        words.iter().any(|word| singular(word) == singular(wanted))
    };
    let asked = split(asked);
    let everyday = matches!(subject.kind, Kind::Thing(_));
    let wanted =
        |word: &String| has(&asked, word) || subject.names.iter().any(|name| akin(name, word));
    let unfit = |word: &&String| {
        UNSAFE.iter().any(|no| word.starts_with(no))
            || listed(UNFIT, word)
            || everyday && listed(OLD, word)
            || subject.kind != Kind::Name && listed(FOREIGN, word)
            // Nobody who speaks of a peso means one of 1943.
            || everyday && word.parse().is_ok_and(|year: u32| (1000..1990).contains(&year))
    };
    if !usable(c)
        || title
            .iter()
            .filter(|word| !wanted(word))
            .any(|word| unfit(&word))
    {
        return None;
    }
    let missing = asked.iter().filter(|word| !has(&title, word)).count();
    let named = match subject.kind {
        Kind::Thing(_) => {
            // The pesos of Mexico are others.
            let here = "philippine".to_owned();
            subject.names.iter().any(|name| has(&title, name))
                && (!asked.contains(&here)
                    || title.iter().chain(&about).any(|word| akin(word, &here)))
        }
        // "Bennu" is also a bird and "Kennedy" also a senator: what else is said has to agree.
        Kind::Name => {
            let there = |word: &&String| has(&title, word) || has(&about, word);
            let same = |word: &&String| {
                !wanted(word) && title.iter().chain(&about).any(|other| akin(other, word))
            };
            asked.iter().filter(there).count() * 3 >= asked.len() * 2
                && (asked.len() > 1 || context.iter().any(|word| same(&word)))
        }
        // The boulders of Bennu, not any.
        Kind::Plain => {
            asked
                .iter()
                .all(|word| has(&title, word) || has(&about, word))
                && subject
                    .names
                    .iter()
                    .any(|name| has(&title, name) || has(&about, name))
        }
    };
    if !named {
        return None;
    }
    // A title about much else is mostly a picture of much else. "On the table" is not much.
    let more = (title.iter())
        .filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() > 3)
        .filter(|word| !wanted(word) && !context.iter().any(|known| akin(known, word)))
        .count();
    if everyday && more > 5 {
        return None;
    }
    Some(more.min(10) as i32 + 3 * missing as i32 + shape(c, upright, film))
}

/// How badly a file fills the picture: upright ones and films come first.
fn shape(c: &Candidate, upright: bool, film: bool) -> i32 {
    let mut bad = 0;
    if c.width > 0 && upright {
        bad += match c.width as f32 / c.height.max(1) as f32 {
            ..1.05 => -2,
            1.9.. => 3,
            _ => 0,
        };
    }
    if c.kind == MediaKind::Video {
        let blink = c.duration > 0.0 && c.duration < 2.0;
        bad += match (blink, film) {
            (true, _) => 6,
            (false, true) => -6,
            (false, false) => -1,
        };
    }
    bad
}

/// Whether a file of the article about `about` shows it. Such an article has portraits, flags and
/// pictures of what else it speaks of, too.
fn shows(c: &Candidate, about: &Subject) -> bool {
    /// The first words of a description say what it is.
    const BEGINS: usize = 14;
    let title = split(&c.title);
    let begins = split(&c.about);
    let words = || title.iter().chain(begins.iter().take(BEGINS));
    let old = |word: &String| {
        !matches!(about.kind, Kind::Name)
            && (listed(OLD, word)
                || word
                    .parse()
                    .is_ok_and(|year: u32| (1000..1990).contains(&year)))
    };
    let named = |word: &String| {
        // "Adobong manok" is adobo.
        let of = |name: &String| akin(name, word) || word.strip_suffix("ng") == Some(name);
        about.names.iter().any(of)
    };
    usable(c)
        && title.iter().chain(&begins).any(named)
        && !words().any(|word| {
            UNSAFE.iter().any(|no| word.starts_with(no)) || listed(UNFIT, word) || old(word)
        })
}

/// Where pictures come from. The tests answer in its place.
pub(crate) trait Web {
    fn search(&mut self, query: &str, options: &SearchOptions) -> Result<SearchResult>;
    fn articles(&mut self, titles: &[String]) -> Result<Vec<Article>>;
    fn find_article(&mut self, words: &str) -> Result<Vec<Article>>;
    fn pictures(&mut self, titles: &[String]) -> Result<Vec<(String, Candidate)>>;
    fn in_article(&mut self, title: &str) -> Result<Vec<Candidate>>;
}

struct Sites;

impl Web for Sites {
    fn search(&mut self, query: &str, options: &SearchOptions) -> Result<SearchResult> {
        footage::search(query, options)
    }

    fn articles(&mut self, titles: &[String]) -> Result<Vec<Article>> {
        wikipedia::articles(titles)
    }

    fn find_article(&mut self, words: &str) -> Result<Vec<Article>> {
        wikipedia::search(words)
    }

    fn pictures(&mut self, titles: &[String]) -> Result<Vec<(String, Candidate)>> {
        wikipedia::pictures(titles)
    }

    fn in_article(&mut self, title: &str) -> Result<Vec<Candidate>> {
        wikipedia::in_article(title)
    }
}

/// Searches for one video: nothing twice, and no site that keeps failing.
pub(crate) struct Finder<'a> {
    web: Box<dyn Web + 'a>,
    /// The pictures that show what is named, by the title they were asked for with.
    pictures: HashMap<String, Candidate>,
    /// Pictures of what the whole video is about.
    pool: Vec<Candidate>,
    /// Any of those suits any sentence.
    wide: bool,
    /// It is a person, a place or a work.
    named: bool,
    /// What the whole video speaks of.
    context: Vec<String>,
    /// NASA and the Internet Archive have something about it.
    archives: bool,
    sites: Vec<Provider>,
    /// Failures in a row, by the place in [`Provider::ALL`].
    misses: [u8; Provider::ALL.len()],
    /// What came back, by what was asked.
    answers: HashMap<String, Vec<Candidate>>,
    used: HashSet<String>,
    asked: usize,
    answered: bool,
    /// How many searches in a row did not get out of this computer.
    offline: u32,
    upright: bool,
    film: bool,
    /// Why there was less to choose from.
    pub warnings: Vec<String>,
}

impl<'a> Finder<'a> {
    /// `film`: moving pictures come first.
    pub fn new(p: &Project, film: bool) -> Self {
        Self::with(p, film, Provider::available(), Sites)
    }

    fn with(p: &Project, film: bool, sites: Vec<Provider>, web: impl Web + 'a) -> Self {
        Self {
            web: Box::new(web),
            pictures: HashMap::new(),
            pool: Vec::new(),
            wide: false,
            named: false,
            context: Vec::new(),
            archives: false,
            sites,
            misses: Default::default(),
            answers: HashMap::new(),
            // "commons-123.jpg" is in the video already.
            used: (p.assets.iter())
                .filter_map(|asset| asset.path.file_stem()?.to_str()?.split_once('-'))
                .map(|(site, id)| format!("{site}:{id}"))
                .collect(),
            asked: 0,
            answered: false,
            offline: 0,
            upright: p.canvas.height > p.canvas.width,
            film,
            warnings: Vec::new(),
        }
    }

    /// Whether no site answered a single search.
    pub fn unanswered(&self) -> bool {
        self.asked > 0 && !self.answered
    }

    /// One question to the encyclopedia, again after a moment when it does not get there.
    fn look<T: Default>(&mut self, ask: impl Fn(&mut dyn Web) -> Result<T>) -> T {
        self.asked += 1;
        for again in 0..=TRIES {
            std::thread::sleep(PAUSE * again);
            match ask(&mut *self.web) {
                Ok(found) => {
                    self.answered = true;
                    return found;
                }
                // Much hangs on each of these, so a slow answer gets a second chance too.
                Err(error) if again == 0 || gone(&error) && again < TRIES => {}
                Err(error) => {
                    let why = format!("Wikipedia: {error:#}");
                    if !self.warnings.contains(&why) {
                        self.warnings.push(why);
                    }
                    break;
                }
            }
        }
        T::default()
    }

    /// Looks up what `story` names, and gets the pictures of it that need no search. That is
    /// quicker, and the first picture of an article about wallets is a wallet.
    pub fn read(&mut self, story: &mut Story, progress: &mut dyn FnMut(&str)) {
        let mut titles = story.titles();
        titles.truncate(wikipedia::AT_ONCE);
        if titles.is_empty() && story.subjects.is_empty() {
            return;
        }
        progress("Searching footage for the things you name");
        if !titles.is_empty() {
            let told = self.look(|web| web.articles(&titles));
            story.settle(&told);
        }
        if let Some(words) = story.unclear() {
            let told = self.look(|web| web.find_article(&words));
            story.found(&told);
        }
        let mut wanted: Vec<String> = (story.subjects.iter().chain(&story.about))
            .flat_map(|subject| subject.pictures.clone())
            .collect();
        wanted.sort();
        wanted.dedup();
        if !wanted.is_empty() {
            // The first picture of a country is its flag.
            let fit = |c: &Candidate| !split(&c.title).iter().any(|word| listed(UNFIT, word));
            self.pictures = (self.look(|web| web.pictures(&wanted)).into_iter())
                .filter(|(_, c)| usable(c) && fit(c))
                .collect();
        }
        (self.wide, self.archives) = (story.wide(), story.archives);
        self.context = story.near(0, usize::MAX);
        let Some(about) = story.about.clone().filter(|_| self.wide) else {
            return;
        };
        self.named = about.kind == Kind::Name;
        if let Some(article) = about.articles.first() {
            self.pool = self.look(|web| web.in_article(article));
            self.pool.retain(|c| shows(c, &about));
        }
        // What the archives have of it, and what all sites have when the article has little.
        const FEW: usize = 4;
        let more = self.archives && (self.film || about.kind == Kind::Name);
        if more || self.pool.len() < FEW {
            let query = about.tries[0].clone();
            let far = !matches!(about.kind, Kind::Thing(topic) if topic != Topic::Sky);
            self.ask(&query, far, progress);
            // It is what everything else hangs on, so a site that was busy is asked once more.
            if !self.answers.contains_key(&query) || self.busy() {
                std::thread::sleep(PAUSE * 2);
                self.answers.remove(&query);
                self.misses = Default::default();
                self.ask(&query, far, progress);
            }
            let found = self.answers.get(&query).cloned().unwrap_or_default();
            let mut found: Vec<(i32, Candidate)> = (found.into_iter())
                .filter_map(|c| {
                    let bad = fits(&c, &about, &query, &self.context, self.upright, self.film)?;
                    Some((bad, c))
                })
                .collect();
            found.sort_by_key(|(bad, _)| *bad);
            self.pool.extend(found.into_iter().map(|(_, c)| c));
        }
    }

    /// Whether a site said that it had no time for the last search.
    fn busy(&self) -> bool {
        (self.warnings.iter()).any(|why| why.contains("too busy") || why.contains("in time"))
    }

    /// The best picture of what all is about that this video does not have yet: one that shows what
    /// is said `near`, too. With `of` only one that shows that.
    fn from_pool(&self, of: Option<&Subject>, near: &[String]) -> Option<&Candidate> {
        let score = |(at, c): (usize, &'_ Candidate)| {
            let words = split(&format!("{} {}", c.title, c.about));
            let has = |wanted: &String| words.iter().any(|word| akin(word, wanted));
            let same = near.iter().filter(|word| has(word)).count() as i32;
            let known = self.context.iter().filter(|word| has(word)).count() as i32;
            let old = split(&c.title).iter().any(|word| {
                word.parse()
                    .is_ok_and(|year: u32| (1000..1980).contains(&year))
                    && !near.contains(word)
            });
            // What a town eats is no picture of the town.
            let title = split(&c.title);
            let eaten =
                |word: &String| is_food(word) && !self.context.iter().any(|w| akin(w, word));
            let odd = self.named && title.iter().any(eaten);
            let bad = shape(c, self.upright, self.film)
                + 6 * i32::from(old)
                + 9 * i32::from(odd)
                + (at / 4) as i32;
            let shows = of.is_none_or(|of| match of.kind {
                // Its title says so: much is said of rain beside "water".
                Kind::Thing(_) => (of.names[..of.names.len() - 1].iter())
                    .any(|name| title.iter().any(|word| singular(word) == singular(name))),
                _ => of.names.iter().any(has),
            });
            (8 * same + 2 * known.min(4) - bad, shows)
        };
        let free = self.pool.iter().enumerate();
        let free = free.filter(|(_, c)| !self.used.contains(&c.id));
        let scored = free.map(|(at, c)| (score((at, c)), at, c));
        let scored = scored.filter(|((_, named), ..)| *named);
        scored
            .max_by_key(|((good, _), at, _)| (*good, std::cmp::Reverse(*at)))
            .map(|(.., c)| c)
    }

    /// Asks the sites once for `query`; those with space and old films only when `far`.
    fn ask(&mut self, query: &str, far: bool, progress: &mut dyn FnMut(&str)) {
        let place = |site: Provider| Provider::ALL.iter().position(|known| *known == site);
        let sites: Vec<Provider> = (self.sites.iter().copied())
            .filter(|site| {
                far && self.archives || !matches!(site, Provider::Nasa | Provider::Archive)
            })
            .filter(|&site| place(site).is_none_or(|at| self.misses[at] < OUT))
            .collect();
        if self.answers.contains_key(query) || sites.is_empty() || self.asked >= SEARCHES {
            return;
        }
        if self.offline > 0 {
            std::thread::sleep(PAUSE * self.offline);
        }
        progress(&format!("Searching footage for \"{query}\""));
        self.asked += 1;
        let options = SearchOptions {
            providers: sites.clone(),
            per_provider: ANSWERS,
            ..SearchOptions::default()
        };
        let mut result = match self.web.search(query, &options) {
            Ok(result) => result,
            Err(error) => {
                self.warnings.push(format!("{error:#}"));
                return;
            }
        };
        // That is this computer's own connection, not the sites.
        if result.candidates.is_empty()
            && result.warnings.len() >= sites.len()
            && result
                .warnings
                .iter()
                .all(|why| why.contains("could not reach"))
        {
            self.offline += 1;
            if self.offline > TRIES {
                self.sites.clear();
                self.warnings.append(&mut result.warnings);
            }
            return;
        }
        self.offline = 0;
        let mut answered = false;
        for site in sites {
            let Some(at) = place(site) else { continue };
            let start = format!("{}:", site.label());
            match result.warnings.iter().find(|why| why.starts_with(&start)) {
                Some(why) => {
                    if self.misses[at] == 0 && !self.warnings.contains(why) {
                        self.warnings.push(why.clone());
                    }
                    self.misses[at] += if why.contains("rate limiting") {
                        // Asking again makes it worse.
                        OUT
                    } else if why.contains("in time") {
                        // Each of these holds everybody up for 20 seconds.
                        2
                    } else {
                        1
                    };
                }
                None => {
                    self.misses[at] = 0;
                    answered = true;
                }
            }
        }
        if !answered {
            return;
        }
        self.answered = true;
        self.answers.insert(query.to_owned(), result.candidates);
    }

    /// The best file for `subject` that this video does not have yet, with `near` said beside it.
    fn next(
        &mut self,
        subject: &Subject,
        near: &[String],
        progress: &mut dyn FnMut(&str),
    ) -> Option<Candidate> {
        let found = self.choose(subject, near, progress)?;
        self.used.insert(found.id.clone());
        Some(found)
    }

    fn choose(
        &mut self,
        subject: &Subject,
        near: &[String],
        progress: &mut dyn FnMut(&str),
    ) -> Option<Candidate> {
        let own = subject.pictures.iter();
        let mut own = own.filter_map(|title| self.pictures.get(title));
        let own = own.find(|c| !self.used.contains(&c.id)).cloned();
        if subject.main {
            // A picture that shows what the sentence says before the one everybody knows.
            let pooled = self.from_pool(None, near).cloned();
            let called = split(subject.name());
            let says = |c: &Candidate| {
                let words = split(&format!("{} {}", c.title, c.about));
                let more = near.iter().filter(|word| !called.contains(word));
                more.filter(|near| words.iter().any(|word| akin(word, near)))
                    .count()
            };
            return match (own, pooled) {
                (Some(own), Some(pooled)) if says(&pooled) <= says(&own) => Some(own),
                (own, pooled) => pooled.or(own),
            };
        }
        // Its own picture, or one of the subject with it: chicken adobo for "chicken".
        let both = self.from_pool(Some(subject), near).cloned();
        let first = match subject.kind {
            Kind::Name => own.or(both),
            _ => both.or(own),
        };
        // Films of rockets there are plenty, and nobody filmed a wallet.
        let sky = subject.kind == Kind::Thing(Topic::Sky);
        if first.is_some() && !(sky && self.film) {
            return first;
        }
        // Another word of a story that has pictures of its own shows one of those.
        let shown = self.wide && !self.pool.is_empty();
        if subject.kind == Kind::Plain && shown {
            return self.from_pool(None, near).cloned();
        }
        // The encyclopedia knows it and has no photo of it: a country has a flag.
        if subject.kind == Kind::Name && !subject.articles.is_empty() {
            return first;
        }
        // The pictures that surely show it are all there already. Another is not worth the risk.
        let there = subject
            .pictures
            .iter()
            .any(|title| self.pictures.contains_key(title));
        let tries = if there && !(sky && self.film) {
            &[]
        } else {
            &subject.tries[..]
        };
        let far = sky || !matches!(subject.kind, Kind::Thing(_));
        for query in tries {
            self.ask(query, far, progress);
            while self.offline > 0 && !self.sites.is_empty() && self.asked < SEARCHES {
                self.ask(query, far, progress);
            }
            let answers = self.answers.get(query).into_iter().flatten();
            let answers = answers.filter(|c| !self.used.contains(&c.id));
            let best = answers.filter_map(|c| {
                let bad = fits(c, subject, query, &self.context, self.upright, self.film)?;
                Some((bad, c))
            });
            if let Some((_, found)) = best.min_by_key(|(bad, _)| *bad) {
                return Some(found.clone());
            }
        }
        let shown = shown && matches!(subject.kind, Kind::Thing(_));
        first.or_else(|| self.from_pool(None, near).filter(|_| shown).cloned())
    }

    /// Finds, downloads and adds a picture of `subject` to the files of `p`.
    pub fn bring(
        &mut self,
        ws: &Workspace,
        dir: &Path,
        p: &mut Project,
        subject: &Subject,
        near: &[String],
        progress: &mut dyn FnMut(&str),
    ) -> Option<String> {
        // A file that is gone or too large is no reason to do without.
        for _ in 0..3 {
            let found = self.next(subject, near, progress)?;
            let mut fetched = footage::fetch(ws, &found.id);
            // The next file may be of another wallet, and there is none after the picture of an article.
            if fetched
                .as_ref()
                .is_err_and(|error| gone(error) || slow(error))
            {
                std::thread::sleep(PAUSE);
                fetched = footage::fetch(ws, &found.id);
            }
            match fetched
                .and_then(|file| footage::add_to_project(ws, p, dir, &file, AssetRole::Broll))
            {
                Ok(id) => return Some(id),
                Err(error) => self.warnings.push(format!("{}: {error:#}", found.id)),
            }
        }
        None
    }
}

/// At most this many files for one video: one for each search.
pub(super) const MOST: usize = SEARCHES;

/// What [`illustrate`] put into a video.
#[derive(Default)]
pub(crate) struct Illustrated {
    /// How many places there were for one.
    pub wanted: usize,
    /// The new items, in order.
    pub items: Vec<String>,
    /// What was searched for and found, in order.
    pub found: Vec<String>,
    /// Not one site answered.
    pub unanswered: bool,
    /// Why there was less to choose from.
    pub warnings: Vec<String>,
}

/// Looks for pictures of what is `said`, which plays until the end of `p`, and lays those it finds
/// over the video, each only while its own thing is talked about. Nothing goes over the stretches
/// that are `taken`. `gate` ends it early.
#[allow(clippy::too_many_arguments)]
pub(crate) fn illustrate(
    ws: &Workspace,
    dir: &Path,
    p: &mut Project,
    said: &Transcript,
    share: Share,
    taken: &[(f64, f64)],
    motion: Option<ExplainerMotion>,
    progress: &mut dyn FnMut(&str),
    gate: &dyn Fn() -> Result<()>,
) -> Result<Illustrated> {
    /// What is behind the pictures would only flash up between two of them for less than this.
    const FLASH: f64 = 0.9;
    let total = p.duration();
    let mut story = story(said);
    let mut finder = Finder::new(p, false);
    finder.read(&mut story, progress);
    let free = |place: &Place| {
        (taken.iter()).all(|&(from, to)| to <= place.from + 0.05 || from >= place.to - 0.05)
    };
    let mut places = places(&story, said, total, share);
    places.retain(free);
    let all = places.len();
    let places = (places.into_iter().enumerate())
        // Those of a long video are spread over all of it.
        .filter(|(n, _)| all <= MOST || (n + 1) * MOST / all > n * MOST / all);
    let mut places: Vec<Place> = places.map(|(_, place)| place).collect();
    // What the video is about chooses first.
    places.sort_by_key(|place| !place.subject.main);
    let mut made = Illustrated {
        wanted: places.len(),
        ..Illustrated::default()
    };
    let mut shots: Vec<(f64, f64, String, String)> = Vec::new();
    for place in places {
        gate()?;
        let near = &place.near;
        let Some(asset) = finder.bring(ws, dir, p, &place.subject, near, progress) else {
            continue;
        };
        let name = place.subject.name().to_owned();
        shots.push((place.from, place.to, asset, name));
    }
    shots.sort_by(|a, b| a.0.total_cmp(&b.0));
    made.found = shots.iter().map(|shot| shot.3.clone()).collect();
    let starts: Vec<f64> = shots.iter().skip(1).map(|shot| shot.0).collect();
    for (n, (from, to, asset, _)) in shots.iter().enumerate() {
        let next = starts.get(n).copied().unwrap_or(total);
        let to = if next - to < FLASH { next } else { *to };
        let track = ops::free_track(p, TrackKind::Overlay, "B-roll", *from, to)?;
        let of = std::slice::from_ref(asset);
        let items = lay_explainer_visuals(p, of, &[(*from, to)], motion, Some((n, &track)))?;
        // Found films begin with titles and slates.
        let file = p.asset(asset).filter(|file| file.kind == AssetKind::Video);
        let len = to - from;
        if let (Some(file), [item]) = (file, items.as_slice())
            && file.duration > len + 1.0
        {
            let path = p.asset_path(dir, file);
            let start = documentary::past_opening(file.duration).min(file.duration - len);
            let start = documentary::lit_start(&path, start, len, file.duration);
            let patch = json!({ "src_in": start });
            let item = item.clone();
            ops::apply(p, &Op::Patch { item, patch })?;
        }
        made.items.extend(items);
    }
    made.unanswered = finder.unanswered();
    made.warnings = finder.warnings;
    Ok(made)
}

/// Says in a first cut what a search for pictures brought.
pub(super) fn report(
    report: &mut EditReport,
    found: &[String],
    unanswered: bool,
    mut warnings: Vec<String>,
) {
    if !found.is_empty() {
        let pictures = count(found.len(), "free picture");
        let line = format!("Found {pictures}: {}", named(found));
        report.summary.push(line);
        report.check(
            "VeeCut found the free pictures by a few words. Check that each one fits what is said.",
            Fix::SwapFound,
        );
    } else if !unanswered {
        let none = "Looked for free pictures and found none that fit";
        report.summary.push(none.into());
    }
    if !warnings.is_empty() {
        warnings.truncate(4);
        let line = if unanswered {
            "The free picture sites did not answer. Look again in a few minutes."
        } else {
            "Some free pictures could not be reached, so there was less to choose from."
        };
        report.check(line, Fix::SearchFailed { why: warnings });
    }
}

/// The things a search found, a few of them by name.
pub(crate) fn named(found: &[String]) -> String {
    const NAMED: usize = 6;
    let mut names: Vec<&str> = Vec::new();
    for name in found {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    let more = names.len().saturating_sub(NAMED);
    names.truncate(NAMED);
    let names = names.join(", ");
    if more > 0 {
        format!("{names} and {more} more")
    } else {
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Canvas, VideoKind};

    /// `text` said at two and a half words a second.
    fn spoken(text: &str) -> Transcript {
        let words = text.split_whitespace().enumerate();
        Transcript {
            asset: "voice".into(),
            provider: crate::speak::PROVIDER.into(),
            language: None,
            duration: 60.0,
            words: words
                .map(|(i, text)| TranscriptWord {
                    text: text.into(),
                    start: i as f64 * 0.4,
                    end: i as f64 * 0.4 + 0.35,
                    confidence: None,
                })
                .collect(),
        }
    }

    const LOST: &str = "Most people waste 40 minutes a day looking for things. First, put one bowl \
        by the door. Keys, wallet, earphones, always there. Charge your phone every night.";

    fn candidate(id: &str, title: &str) -> Candidate {
        serde_json::from_value(serde_json::json!({
            "id": id, "provider": "commons", "kind": "image", "title": title, "page_url": "",
            "thumb_url": "", "width": 1600, "height": 1200, "duration": 0.0, "license": "CC0",
            "license_url": null, "author": null, "flag": false, "flag_reason": null,
        }))
        .unwrap()
    }

    /// What the sites answer in a test, and what they were asked.
    #[derive(Default)]
    struct Fake {
        /// Titles that a search for something finds.
        found: Vec<(&'static str, Vec<Candidate>)>,
        articles: Vec<Article>,
        pictures: Vec<(&'static str, Candidate)>,
        in_article: Vec<Candidate>,
        /// How many questions do not get out of this computer.
        gone: usize,
        /// Sites that say no.
        no: Vec<(Provider, &'static str)>,
        asked: std::rc::Rc<std::cell::RefCell<Vec<(String, Vec<Provider>)>>>,
    }

    impl Fake {
        fn reached(&mut self) -> Result<()> {
            let gone = self.gone > 0;
            self.gone = self.gone.saturating_sub(1);
            anyhow::ensure!(!gone, "could not reach en.wikipedia.org");
            Ok(())
        }
    }

    impl Web for Fake {
        fn search(&mut self, query: &str, options: &SearchOptions) -> Result<SearchResult> {
            let sites = options.providers.clone();
            let lost = self.reached().is_err();
            let mut warnings: Vec<String> = Vec::new();
            for site in &sites {
                let no = self
                    .no
                    .iter()
                    .find(|(no, _)| no == site)
                    .map(|(_, why)| *why);
                let why = if lost { Some("could not reach it") } else { no };
                warnings.extend(why.map(|why| format!("{}: {why}", site.label())));
            }
            self.asked.borrow_mut().push((query.into(), sites));
            let found = self.found.iter().find(|(asked, _)| *asked == query);
            Ok(SearchResult {
                candidates: found
                    .filter(|_| !lost)
                    .map(|(_, all)| all.clone())
                    .unwrap_or_default(),
                warnings,
            })
        }

        fn articles(&mut self, titles: &[String]) -> Result<Vec<Article>> {
            self.reached()?;
            let there = self.articles.iter().filter(|a| titles.contains(&a.asked));
            Ok(there.cloned().collect())
        }

        fn find_article(&mut self, _: &str) -> Result<Vec<Article>> {
            Ok(Vec::new())
        }

        fn pictures(&mut self, titles: &[String]) -> Result<Vec<(String, Candidate)>> {
            self.reached()?;
            let there = self
                .pictures
                .iter()
                .map(|(title, c)| ((*title).to_owned(), c.clone()));
            Ok(there.filter(|(title, _)| titles.contains(title)).collect())
        }

        fn in_article(&mut self, _: &str) -> Result<Vec<Candidate>> {
            self.reached()?;
            Ok(self.in_article.clone())
        }
    }

    const SITES: [Provider; 3] = [Provider::Nasa, Provider::Commons, Provider::Openverse];

    /// The files that `text` gets, by the word that names them.
    fn found(text: &str, fake: Fake) -> (Vec<(String, Option<String>)>, Vec<String>) {
        let p = Project::new("Script", VideoKind::Explainer, Canvas::vertical());
        let said = spoken(text);
        let mut story = super::story(&said);
        let mut finder = Finder::with(&p, false, SITES.to_vec(), fake);
        finder.read(&mut story, &mut |_| {});
        let end = said.words.last().unwrap().end;
        let mut places = places(&story, &said, end + 1.0, Share::WORDS);
        places.sort_by_key(|place| !place.subject.main);
        let mut found: Vec<(usize, Option<String>)> = Vec::new();
        for place in &places {
            let file = finder.next(&place.subject, &place.near, &mut |_| {});
            found.push((place.subject.word, file.map(|file| file.title)));
        }
        found.sort_by_key(|(word, _)| *word);
        let word = |at: usize| said.words[at].text.clone();
        let found = found
            .into_iter()
            .map(|(at, file)| (word(at), file))
            .collect();
        (found, finder.warnings)
    }

    fn pairs(found: &[(String, Option<String>)]) -> Vec<(&str, &str)> {
        let file = |file: &Option<String>| file.clone().unwrap_or_default();
        let files: Vec<(&str, String)> = found.iter().map(|(w, f)| (w.as_str(), file(f))).collect();
        files.into_iter().map(|(w, f)| (w, &*f.leak())).collect()
    }

    #[test]
    fn a_picture_shows_while_its_thing_is_named_and_a_line_without_one_has_none() {
        let said = spoken(LOST);
        let story = super::story(&said);
        let places = super::places(&story, &said, 11.2, Share::WORDS);
        let word = |place: &Place| said.words[place.subject.word].text.as_str();
        // "door" is the last word of its sentence and "wallet" is over at once.
        assert_eq!(
            places.iter().map(word).collect::<Vec<_>>(),
            ["bowl", "Keys,", "earphones,", "phone"]
        );
        assert_eq!(places[0].from, 4.0, "from the start of its sentence");
        for pair in places.windows(2) {
            assert!(pair[0].to <= pair[1].from + 1e-9, "{pair:?}");
        }
        assert!(places.iter().all(|p| p.to - p.from >= SHORTEST - 1e-9));
        assert_eq!(places.last().unwrap().to, 11.2);
        // Somebody on camera is seen in between.
        let few = super::places(&story, &said, 11.2, Share::SPEAKER);
        assert!(few.len() < places.len() && few[0].from >= 3.0);
        for pair in few.windows(2) {
            assert!(pair[1].from - pair[0].to >= 3.0 - 1e-9, "{pair:?}");
        }
    }

    #[test]
    fn nothing_is_asked_twice_a_failing_site_is_left_out_and_no_file_comes_twice() {
        let fake = Fake {
            found: vec![(
                "camera",
                vec![
                    candidate("commons:1", "SAVE Award winner with a camera"),
                    candidate("commons:2", "Camera"),
                    candidate("commons:3", "Camera on the market"),
                ],
            )],
            no: vec![(Provider::Openverse, "too many people are rate limiting")],
            ..Fake::default()
        };
        let asked = fake.asked.clone();
        let text =
            "I love my camera. Then another camera. And one camera more. A battery. My drone.";
        let (files, warnings) = found(text, fake);
        assert_eq!(
            pairs(&files),
            [
                ("camera.", "Camera"),
                ("camera.", "Camera on the market"),
                ("camera", ""),
                ("battery.", ""),
                ("drone.", "")
            ]
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let asked = asked.borrow();
        let once: HashSet<&str> = asked.iter().map(|(query, _)| query.as_str()).collect();
        assert_eq!(asked.len(), once.len(), "{asked:?}");
        assert_eq!(
            asked[0].1,
            [Provider::Commons, Provider::Openverse],
            "NASA has no cameras"
        );
        assert_eq!(asked[1].1, [Provider::Commons], "Openverse is out");
    }

    #[test]
    fn a_connection_that_comes_back_costs_no_picture() {
        let look = |gone: usize| {
            let fake = Fake {
                gone,
                found: vec![("camera", vec![candidate("commons:1", "Camera")])],
                ..Fake::default()
            };
            found("It is a camera.", fake).0[0].1.is_some()
        };
        assert!(look(2) && !look(99), "and it ends");
    }

    #[test]
    fn what_surely_shows_a_thing_is_asked_for_at_once_and_only_the_rest_is_searched_for() {
        let fake = Fake {
            gone: 1,
            pictures: vec![
                ("Wallet", candidate("commons:1", "Portemonnaie")),
                ("Key (lock)", candidate("commons:2", "Standard lock key")),
            ],
            found: vec![
                (
                    "leather wallet",
                    vec![candidate("commons:9", "Wallet on a table")],
                ),
                ("alarm clock", vec![candidate("commons:8", "Alarm clock")]),
            ],
            ..Fake::default()
        };
        let asked = fake.asked.clone();
        let (files, _) = found(
            "Take a wallet. Take the keys. And another wallet. Set a clock.",
            fake,
        );
        assert_eq!(
            pairs(&files),
            [
                ("wallet.", "Portemonnaie"),
                ("keys.", "Standard lock key"),
                ("wallet.", ""),
                ("clock.", "Alarm clock")
            ]
        );
        assert_eq!(asked.borrow().len(), 1);
    }

    const MAYON: &str = "Mayon Volcano looks perfect. It has erupted fifty times. The cone is high. \
        Farmers still plant rice on the slopes. Follow for more.";

    /// The pictures of an article, and what searches for its plain words would bring.
    fn mayon() -> Fake {
        let named = |id: &str, title: &str, about: &str| Candidate {
            about: about.into(),
            ..candidate(id, title)
        };
        Fake {
            articles: vec![Article {
                asked: "Mayon Volcano".into(),
                title: "Mayon".into(),
                text: "An active volcano in Albay. Farmers live near it.".into(),
                picture: Some("File:Mayon.jpg".into()),
            }],
            pictures: vec![
                ("File:Mayon.jpg", candidate("commons:1", "Mount Mayon")),
                ("Paddy field", candidate("commons:7", "Terraces")),
            ],
            in_article: vec![
                candidate("commons:2", "Flag of Albay"),
                candidate("commons:3", "Locator map of Mayon"),
                named("commons:4", "Glow", "Mayon Volcano from a church"),
                named(
                    "commons:5",
                    "MayonVolcano 2018",
                    "Eruption column of the Mayon volcano",
                ),
                candidate("commons:6", "Governor of Mayon"),
                candidate("commons:8", "Statue"),
            ],
            found: vec![(
                "mayon volcano cone",
                vec![candidate("nasa:1", "SA Cone Move")],
            )],
            ..Fake::default()
        }
    }

    #[test]
    fn every_picture_of_a_story_about_one_thing_shows_that_or_what_is_named() {
        let fake = mayon();
        let asked = fake.asked.clone();
        let (files, _) = found(MAYON, fake);
        let files = pairs(&files);
        assert_eq!(files[0].1, "Mount Mayon");
        assert_eq!(
            files[1].1, "MayonVolcano 2018",
            "it shows an eruption: {files:?}"
        );
        let farm = files.iter().find(|(word, _)| *word == "Farmers").unwrap();
        assert_eq!(farm.1, "Terraces");
        for no in ["Flag", "map", "Governor", "Statue", "Cone"] {
            assert!(
                !files.iter().any(|(_, file)| file.contains(no)),
                "{files:?}"
            );
        }
        for (_, sites) in asked.borrow().iter() {
            assert!(
                !sites.contains(&Provider::Nasa),
                "a volcano is not in space"
            );
        }
    }

    #[test]
    fn a_picture_that_is_about_something_else_is_left_out() {
        let story = super::story(&spoken(
            "Kennedy Space Center is by the sea. I took my camera to the rocket. The path to the \
             launch was long.",
        ));
        let fit = |word: &str, asked: &str, title: &str, about: &str| {
            let subject = story
                .subjects
                .iter()
                .find(|s| s.names.iter().any(|n| n == word));
            let c = Candidate {
                about: about.into(),
                ..candidate("commons:1", title)
            };
            let context = story.near(0, usize::MAX);
            fits(&c, subject.unwrap(), asked, &context, true, false)
        };
        let camera = |title: &str| fit("camera", "camera", title, "");
        assert!(camera("Camera") < camera("Camera at a railway station"));
        for no in [
            "Camera ownership in 2013",
            "Leaflet that asks for a camera",
            "Camera in the museum of Salisbury",
            "Camera des deputes",
            "Camera of 1943",
            "Child molester with a camera",
            "Senate commerce hearing witness before the camera testimony committee",
        ] {
            assert_eq!(camera(no), None, "{no}");
        }
        let center = |title: &str| fit("kennedy", "kennedy space center", title, "");
        assert!(center("Kennedy Space Center from above").is_some());
        assert_eq!(center("Senator John Kennedy speaks"), None);
        let path =
            |title: &str, about: &str| fit("path", "kennedy space center path", title, about);
        assert_eq!(path("A path in the woods", ""), None);
        assert!(path("The path of a rocket", "Kennedy Space Center").is_some());
        let small = Candidate {
            width: 320,
            height: 240,
            ..candidate("commons:1", "Camera")
        };
        assert!(!usable(&small));
    }
}
