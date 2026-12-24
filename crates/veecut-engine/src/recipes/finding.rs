//! Free pictures for what is said: which moments get one, the searches for them, and which of the
//! answers fit. Only words of the script go out, and only when somebody asked for pictures.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use serde_json::json;

use super::speech::lay_explainer_visuals;
use super::subjects::{Query, Subject, singular, subjects};
use super::{EditReport, ExplainerMotion, count, documentary};
use crate::fix::Fix;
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
const UNFIT: &str = "logo icon map chart graph diagram infographic statistics ownership slide \
    presentation screenshot poster leaflet brochure flyer pamphlet stamp seal flag patch plaque \
    award prize winner ceremony conference wikimania workshop lecture seminar cover sign signage \
    advertisement patent font alphabet manuscript coat emblem svg pdf";

/// Words of museums and old places. Somebody who speaks of a bowl means one from the kitchen.
const OLD: &str = "museum century ancient antique roman medieval dynasty tomb excavation \
    archaeological archaeology neolithic egyptian greek ottoman victorian heritage geograph";

/// A stretch of the video and what a picture there would show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub from: f64,
    pub to: f64,
    pub subject: Subject,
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

/// The moments of `said`, which plays until `total`, that a picture could show. The first thing a
/// sentence names shows from its start, the next from its own word on.
pub(crate) fn places(said: &Transcript, total: f64, share: Share) -> Vec<Place> {
    /// How long a sentence may wait for what it is about.
    const WAITS: f64 = 1.4;
    /// The picture is there just before its word.
    const LEAD: f64 = 0.08;
    let texts: Vec<&str> = said.words.iter().map(|word| word.text.as_str()).collect();
    let mut found = subjects(&texts).into_iter().peekable();
    let sentences = said.sentences();
    let mut out: Vec<Place> = Vec::new();
    for (n, sentence) in sentences.iter().enumerate() {
        let start = if n == 0 { 0.0 } else { sentence.start };
        let end = sentences.get(n + 1).map_or(total, |next| next.start);
        let mut own: Vec<(f64, Subject)> = Vec::new();
        while let Some(subject) = found.next_if(|subject| subject.word < sentence.end_word) {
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
        let ends: Vec<f64> = (own.iter().skip(1).map(|next| next.0))
            .chain([end])
            .collect();
        for ((from, subject), until) in own.into_iter().zip(ends) {
            let near = |last: &Place| last.to + share.apart > from + 1e-6;
            if from + 1e-6 < share.after || share.apart > 0.0 && out.last().is_some_and(near) {
                continue;
            }
            let to = if until - from <= share.stays + 1.0 && share.apart == 0.0 {
                until
            } else {
                until.min(from + share.stays)
            };
            out.push(Place { from, to, subject });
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

/// How badly a found file suits a search, or nothing when it does not at all.
fn fits(c: &Candidate, query: &Query, upright: bool, film: bool) -> Option<i32> {
    let title = c.title.to_lowercase();
    let words: Vec<&str> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= 2)
        .collect();
    let has = |wanted: &str| words.iter().any(|word| singular(word) == singular(wanted));
    let asked = || query.ask.split([' ', '-']).filter(|word| word.len() > 2);
    let old = if query.everyday { OLD } else { "" };
    let mut unfit = [UNFIT, old]
        .into_iter()
        .flat_map(str::split_ascii_whitespace);
    if words
        .iter()
        .any(|word| UNSAFE.iter().any(|no| word.starts_with(no)))
        || unfit.any(|no| has(no) && !asked().any(|word| singular(word) == no))
    {
        return None;
    }
    let missing = asked().filter(|word| !has(word)).count();
    let named = if query.names.is_empty() {
        missing * 3 <= asked().count() && missing < asked().count()
    } else {
        query.names.iter().any(|name| has(name))
    };
    if !named || !usable(c) {
        return None;
    }
    // A title about much else is mostly a picture of much else. "On the table" is not much.
    let more = (words.iter())
        .filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() > 3)
        .filter(|word| {
            let same = |known: &str| singular(known) == singular(word);
            !asked().any(same) && !query.names.iter().any(|name| same(name))
        })
        .count();
    let mut bad = more.min(10) as i32 + 3 * missing as i32;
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
    Some(bad)
}

type Search<'a> = Box<dyn FnMut(&str, &SearchOptions) -> Result<SearchResult> + 'a>;
type LookUp<'a> = Box<dyn FnMut(&[String]) -> Result<Vec<(String, Candidate)>> + 'a>;

/// Searches for one video: nothing twice, and no site that keeps failing.
pub(crate) struct Finder<'a> {
    search: Search<'a>,
    look_up: LookUp<'a>,
    /// The first pictures of the articles about what is named.
    articles: HashMap<String, Candidate>,
    sites: Vec<Provider>,
    /// Failures in a row, by the place in [`Provider::ALL`].
    misses: [u8; Provider::ALL.len()],
    /// What fits, best first, by what was asked.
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
        let sites = Provider::available();
        Self::with(p, film, sites, footage::search, footage::of_articles)
    }

    fn with(
        p: &Project,
        film: bool,
        sites: Vec<Provider>,
        search: impl FnMut(&str, &SearchOptions) -> Result<SearchResult> + 'a,
        look_up: impl FnMut(&[String]) -> Result<Vec<(String, Candidate)>> + 'a,
    ) -> Self {
        Self {
            search: Box::new(search),
            look_up: Box::new(look_up),
            articles: HashMap::new(),
            sites,
            misses: Default::default(),
            answers: HashMap::new(),
            used: HashSet::new(),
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

    /// Asks once for all of `subjects` that have an article: that is quicker than a search for each,
    /// and the first picture of an article about wallets is a wallet.
    pub fn look_up<'s>(
        &mut self,
        subjects: impl Iterator<Item = &'s Subject>,
        progress: &mut dyn FnMut(&str),
    ) {
        let mut titles: Vec<String> = subjects.filter_map(|s| s.article.clone()).collect();
        titles.sort();
        titles.dedup();
        if titles.is_empty() {
            return;
        }
        progress("Searching footage for the things you name");
        self.asked += 1;
        for again in 0..=TRIES {
            std::thread::sleep(PAUSE * again);
            match (self.look_up)(&titles) {
                Ok(found) => {
                    self.answered = true;
                    self.articles = found.into_iter().collect();
                    return;
                }
                // Everything hangs on this one, so a slow answer gets a second chance too.
                Err(error) if again == 0 || gone(&error) && again < TRIES => {}
                Err(error) => return self.warnings.push(format!("Wikipedia: {error:#}")),
            }
        }
    }

    /// Asks the sites once for `query`.
    fn ask(&mut self, query: &Query, progress: &mut dyn FnMut(&str)) {
        let place = |site: Provider| Provider::ALL.iter().position(|known| *known == site);
        let sites: Vec<Provider> = (self.sites.iter().copied())
            // Space and old films; nobody finds a wallet there.
            .filter(|site| !(query.everyday && matches!(site, Provider::Nasa | Provider::Archive)))
            .filter(|&site| place(site).is_none_or(|at| self.misses[at] < OUT))
            .collect();
        if self.answers.contains_key(&query.ask) || sites.is_empty() || self.asked >= SEARCHES {
            return;
        }
        if self.offline > 0 {
            std::thread::sleep(PAUSE * self.offline);
        }
        progress(&format!("Searching footage for \"{}\"", query.ask));
        self.asked += 1;
        let options = SearchOptions {
            providers: sites.clone(),
            per_provider: ANSWERS,
            ..SearchOptions::default()
        };
        let mut result = match (self.search)(&query.ask, &options) {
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
        let mut fit: Vec<(i32, Candidate)> = (result.candidates.into_iter())
            .filter_map(|c| Some((fits(&c, query, self.upright, self.film)?, c)))
            .collect();
        fit.sort_by_key(|(bad, _)| *bad);
        let fit = fit.into_iter().map(|(_, c)| c).collect();
        self.answers.insert(query.ask.clone(), fit);
    }

    /// The best file for `subject` that this video does not have yet.
    fn next(&mut self, subject: &Subject, progress: &mut dyn FnMut(&str)) -> Option<Candidate> {
        let article = subject.article.as_ref();
        let mut article = article.and_then(|title| self.articles.remove(title));
        article = article.filter(|c| usable(c) && self.used.insert(c.id.clone()));
        // Nobody filmed a wallet, but rockets there are plenty.
        let everyday = subject.tries.iter().any(|query| query.everyday);
        if article.is_some() && (everyday || !self.film) {
            return article;
        }
        for query in &subject.tries {
            self.ask(query, progress);
            while self.offline > 0 && !self.sites.is_empty() && self.asked < SEARCHES {
                self.ask(query, progress);
            }
            let answers = self.answers.get(&query.ask).into_iter().flatten();
            if let Some(found) = answers.into_iter().find(|c| !self.used.contains(&c.id)) {
                self.used.insert(found.id.clone());
                return Some(found.clone());
            }
        }
        article
    }

    /// Finds, downloads and adds a picture of `subject` to the files of `p`.
    pub fn bring(
        &mut self,
        ws: &Workspace,
        dir: &Path,
        p: &mut Project,
        subject: &Subject,
        progress: &mut dyn FnMut(&str),
    ) -> Option<String> {
        // A file that is gone or too large is no reason to do without.
        for _ in 0..3 {
            let found = self.next(subject, progress)?;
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
    /// The new items, in order.
    pub items: Vec<String>,
    /// What was searched for and found, in order.
    pub found: Vec<String>,
    /// Not one site answered.
    pub unanswered: bool,
    /// Why there was less to choose from.
    pub warnings: Vec<String>,
}

/// Looks for a picture for each of `places` and lays those it finds over the video, each only
/// while its own thing is talked about. `gate` ends it early.
#[allow(clippy::too_many_arguments)]
pub(crate) fn illustrate(
    ws: &Workspace,
    dir: &Path,
    p: &mut Project,
    places: Vec<Place>,
    motion: Option<ExplainerMotion>,
    progress: &mut dyn FnMut(&str),
    gate: &dyn Fn() -> Result<()>,
) -> Result<Illustrated> {
    /// What is behind the pictures would only flash up between two of them for less than this.
    const FLASH: f64 = 0.9;
    let total = p.duration();
    let all = places.len();
    let places = (places.into_iter().enumerate())
        // Those of a long video are spread over all of it.
        .filter(|(n, _)| all <= MOST || (n + 1) * MOST / all > n * MOST / all);
    let places: Vec<Place> = places.map(|(_, place)| place).collect();
    let mut finder = Finder::new(p, false);
    finder.look_up(places.iter().map(|place| &place.subject), progress);
    let mut made = Illustrated::default();
    let mut shots: Vec<(f64, f64, String)> = Vec::new();
    for place in places {
        gate()?;
        let Some(asset) = finder.bring(ws, dir, p, &place.subject, progress) else {
            continue;
        };
        made.found.push(place.subject.name().to_owned());
        shots.push((place.from, place.to, asset));
    }
    let starts: Vec<f64> = shots.iter().skip(1).map(|shot| shot.0).collect();
    for (n, (from, to, asset)) in shots.iter().enumerate() {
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

    #[test]
    fn a_picture_shows_while_its_thing_is_named_and_a_line_without_one_has_none() {
        let said = spoken(LOST);
        let places = places(&said, 11.2, Share::WORDS);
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
        let few = super::places(&said, 11.2, Share::SPEAKER);
        assert!(few.len() < places.len() && few[0].from >= 3.0);
        for pair in few.windows(2) {
            assert!(pair[1].from - pair[0].to >= 3.0 - 1e-9, "{pair:?}");
        }
    }

    #[test]
    fn nothing_is_asked_twice_a_failing_site_is_left_out_and_no_file_comes_twice() {
        let p = Project::new("Script", VideoKind::Explainer, Canvas::vertical());
        let said = spoken("₱50 is money. ₱100 is money. A bank. My keys.");
        let texts: Vec<&str> = said.words.iter().map(|w| w.text.as_str()).collect();
        let mut asked: Vec<(String, usize)> = Vec::new();
        let search = |query: &str, options: &SearchOptions| {
            asked.push((query.into(), options.providers.len()));
            let answer = match query {
                "philippine peso banknote" => vec![
                    candidate("commons:1", "SAVE Award winner with a peso"),
                    candidate("commons:2", "Philippine peso"),
                    candidate("commons:3", "Peso bills in a hand at the market"),
                ],
                "bank building" => vec![candidate("commons:4", "World map of banks")],
                _ => Vec::new(),
            };
            Ok(SearchResult {
                candidates: answer,
                warnings: (options.providers.contains(&Provider::Openverse))
                    .then(|| "Openverse: too many people are rate limiting".to_owned())
                    .into_iter()
                    .collect(),
            })
        };
        let sites = vec![Provider::Nasa, Provider::Commons, Provider::Openverse];
        let mut finder = Finder::with(&p, false, sites, search, |_| Ok(Vec::new()));
        let found: Vec<Option<String>> = subjects(&texts)
            .iter()
            .map(|subject| Some(finder.next(subject, &mut |_| {})?.id))
            .collect();
        let id = |id: &str| Some(id.to_owned());
        assert_eq!(
            found,
            [id("commons:2"), None, id("commons:3"), None, None, None]
        );
        assert_eq!(finder.warnings.len(), 1);
        assert!(!finder.unanswered());
        drop(finder);
        let queries: Vec<&str> = asked.iter().map(|(query, _)| query.as_str()).collect();
        let once: HashSet<&str> = queries.iter().copied().collect();
        assert_eq!(queries.len(), once.len(), "{queries:?}");
        assert!(queries.contains(&"key ring") && queries.contains(&"keys"));
        assert_eq!(
            (asked[0].1, asked[3].1),
            (2, 1),
            "NASA has no money, Openverse is out"
        );
    }

    #[test]
    fn a_connection_that_comes_back_costs_no_picture() {
        let p = Project::new("Script", VideoKind::Explainer, Canvas::vertical());
        let wallet = &subjects(&["my", "wallet"])[0];
        let look = |gone: usize| {
            let mut asked = 0;
            let search = |_: &str, options: &SearchOptions| {
                asked += 1;
                let lost = asked <= gone;
                let why = |site: &Provider| format!("{}: could not reach it", site.label());
                Ok(SearchResult {
                    candidates: (!lost)
                        .then(|| candidate("commons:1", "Wallet"))
                        .into_iter()
                        .collect(),
                    warnings: (options.providers.iter().filter(|_| lost))
                        .map(why)
                        .collect(),
                })
            };
            let sites = vec![Provider::Commons, Provider::Openverse];
            let mut finder = Finder::with(&p, false, sites, search, |_| Ok(Vec::new()));
            let found = finder.next(wallet, &mut |_| {}).is_some();
            (found, finder.unanswered())
        };
        assert_eq!(look(2), (true, false));
        assert_eq!(look(99), (false, true), "and it ends");
    }

    #[test]
    fn everything_with_an_article_is_asked_for_at_once_and_searched_for_only_after() {
        let p = Project::new("Script", VideoKind::Explainer, Canvas::vertical());
        let said = ["my", "wallet", "keys", "wallet"];
        let subjects = subjects(&said);
        let mut searched = 0;
        let mut looked = Vec::new();
        let search = |_: &str, _: &SearchOptions| {
            searched += 1;
            Ok(SearchResult {
                candidates: vec![candidate("commons:9", "Wallet on a table")],
                warnings: Vec::new(),
            })
        };
        let look_up = |titles: &[String]| {
            looked.push(titles.to_vec());
            anyhow::ensure!(looked.len() > 1, "could not reach en.wikipedia.org");
            Ok(vec![
                ("Wallet".into(), candidate("commons:1", "Portemonnaie")),
                (
                    "Key (lock)".into(),
                    candidate("commons:2", "Standard lock key"),
                ),
            ])
        };
        let mut finder = Finder::with(&p, false, vec![Provider::Commons], search, look_up);
        finder.look_up(subjects.iter(), &mut |_| {});
        let mut next = |n: usize| finder.next(&subjects[n], &mut |_| {}).map(|c| c.id);
        let found = [next(0), next(1), next(2)].map(Option::unwrap);
        assert_eq!(found, ["commons:1", "commons:2", "commons:9"]);
        drop(finder);
        assert_eq!((searched, looked.len()), (1, 2), "again after a moment");
        assert_eq!(looked[1], ["Key (lock)", "Wallet"]);
    }

    #[test]
    fn a_picture_that_is_about_something_else_is_left_out() {
        let texts = ["my", "phone", "and", "Kennedy", "Space", "Center"];
        let found = subjects(&texts);
        let fit = |n: usize, title: &str| {
            fits(
                &candidate("commons:1", title),
                &found[n].tries[0],
                true,
                false,
            )
        };
        assert!(fit(0, "Smartphone") < fit(0, "Smartphone use at a railway station"));
        for no in [
            "Smartphone ownership in 2013",
            "Leaflet that asks for a smartphone",
            "Phone in the museum of Salisbury",
            "Phoneme chart",
            "Child molester with a phone",
        ] {
            assert_eq!(fit(0, no), None, "{no}");
        }
        assert!(fit(1, "Kennedy Space Center from above").is_some());
        assert_eq!(fit(1, "Senator John Kennedy speaks"), None);
        let small = Candidate {
            width: 320,
            height: 240,
            ..candidate("commons:1", "Smartphone")
        };
        assert_eq!(fits(&small, &found[0].tries[0], true, false), None);
    }
}
