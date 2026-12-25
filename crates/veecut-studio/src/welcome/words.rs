//! What somebody typed on the start screen: a wish such as "make a vlog of our trip", or the very
//! words of the video.

use veecut_engine::{project::VideoKind, sfx::Bed};

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Read {
    /// It says what to make. Otherwise the words themselves go into the video.
    pub wish: bool,
    /// What a wish names.
    pub kind: Option<VideoKind>,
    pub shape: Option<&'static str>,
    /// How the music of a video cut to music should be.
    pub mood: Option<Bed>,
    /// A wish that asks for more than a kind and a shape.
    pub more: bool,
    pub words: usize,
    pub lines: usize,
    /// Every line is short enough to stand on the screen.
    pub short: bool,
    /// Lyrics with their times, as `[01:23.4] la la`.
    pub timed: bool,
}

/// How a request begins, in English and Taglish.
const ASKS: &[&str] = &[
    "make", "create", "edit", "turn", "cut", "build", "generate", "trim", "add", "please", "can",
    "help", "i want", "i need", "gawa", "gawin", "gumawa", "gawan", "igawa", "pagawa", "paki",
    "pakigawa", "pakiedit", "paedit", "i edit", "ieditin", "lagyan", "gusto",
];

/// How a sentence of a script may begin too, so these ask for something only with a kind behind them.
const MAY_ASK: &[&str] = &[
    "give", "i'd like", "show", "find", "get", "pick", "extract", "split", "chop", "pull",
    "bigyan", "hanapin", "kunin", "kuhanin", "piliin", "gupitin", "hatiin", "pwede", "puwede",
];

/// Several short ones out of one long one, whatever the long one is called.
const SEVERAL: &[&str] = &["shorts", "reels", "clips", "tiktoks"];
const LONG: &[&str] = &[
    "podcast",
    "interview",
    "livestream",
    "stream",
    "webinar",
    "episode",
    "talk",
    "speech",
    "lecture",
    "vod",
];

/// The first one that a wish holds is what it is for: what a video is about comes before where it
/// goes.
const KINDS: &[(&str, VideoKind)] = &[
    ("music video", VideoKind::MusicVideo),
    ("lyric video", VideoKind::MusicVideo),
    ("lyrics", VideoKind::MusicVideo),
    ("best moments", VideoKind::Clips),
    ("best parts", VideoKind::Clips),
    ("best part", VideoKind::Clips),
    ("best clips", VideoKind::Clips),
    ("best bits", VideoKind::Clips),
    ("good parts", VideoKind::Clips),
    ("funny moments", VideoKind::Clips),
    ("viral clips", VideoKind::Clips),
    ("viral moments", VideoKind::Clips),
    ("magagandang parte", VideoKind::Clips),
    ("magagandang part", VideoKind::Clips),
    ("magagandang moments", VideoKind::Clips),
    ("pinakamagandang parte", VideoKind::Clips),
    ("pinakamagandang moments", VideoKind::Clips),
    ("short clips", VideoKind::Clips),
    ("highlights", VideoKind::Clips),
    ("documentary", VideoKind::Documentary),
    ("docu", VideoKind::Documentary),
    ("faceless", VideoKind::Explainer),
    ("explainer", VideoKind::Explainer),
    ("voice over", VideoKind::Explainer),
    ("voiceover", VideoKind::Explainer),
    ("narration", VideoKind::Explainer),
    ("podcast", VideoKind::Podcast),
    ("interview", VideoKind::Podcast),
    ("tutorial", VideoKind::Tutorial),
    ("how to", VideoKind::Tutorial),
    ("screen recording", VideoKind::Tutorial),
    ("vlog", VideoKind::Vlog),
    ("montage", VideoKind::Vlog),
    ("travel", VideoKind::Vlog),
    ("promo", VideoKind::Promo),
    ("ad", VideoKind::Promo),
    ("commercial", VideoKind::Promo),
    ("patalastas", VideoKind::Promo),
    ("long video", VideoKind::TalkingHeadLong),
    ("youtube short", VideoKind::TalkingHeadShort),
    ("youtube shorts", VideoKind::TalkingHeadShort),
    ("youtube", VideoKind::TalkingHeadLong),
    ("short", VideoKind::TalkingHeadShort),
    ("shorts", VideoKind::TalkingHeadShort),
    ("reel", VideoKind::TalkingHeadShort),
    ("reels", VideoKind::TalkingHeadShort),
    ("tiktok", VideoKind::TalkingHeadShort),
];

const SHAPES: &[(&str, &str)] = &[
    ("9:16", "9:16"),
    ("16:9", "16:9"),
    ("1:1", "1:1"),
    ("4:5", "4:5"),
    ("vertical", "9:16"),
    ("patayo", "9:16"),
    ("tiktok", "9:16"),
    ("reel", "9:16"),
    ("reels", "9:16"),
    ("shorts", "9:16"),
    ("horizontal", "16:9"),
    ("landscape", "16:9"),
    ("pahiga", "16:9"),
    ("youtube", "16:9"),
    ("square", "1:1"),
];

/// What people say of music, after which VeeCut chooses its own.
const MOODS: &[(&str, Bed)] = &[
    ("chill", Bed::Pads),
    ("calm", Bed::Pads),
    ("relaxing", Bed::Pads),
    ("soft", Bed::Pads),
    ("lofi", Bed::Pads),
    ("kalmado", Bed::Pads),
    ("kalmadong", Bed::Pads),
    ("gentle", Bed::Plucks),
    ("acoustic", Bed::Plucks),
    ("upbeat", Bed::Beat),
    ("happy", Bed::Beat),
    ("fun", Bed::Beat),
    ("masaya", Bed::Beat),
    ("masayang", Bed::Beat),
    ("arcade", Bed::Arcade),
    ("game", Bed::Arcade),
    ("scary", Bed::Forest),
    ("horror", Bed::Forest),
    ("nakakatakot", Bed::Forest),
];

const MUSIC: &[&str] = &["music", "song", "musika", "tugtog", "kanta"];

/// Words that add nothing to a kind and a shape.
const SMALL: &[&str] = &[
    "a",
    "an",
    "as",
    "the",
    "my",
    "our",
    "this",
    "these",
    "of",
    "from",
    "for",
    "into",
    "out",
    "some",
    "to",
    "with",
    "it",
    "me",
    "you",
    "video",
    "videos",
    "clip",
    "clips",
    "recording",
    "footage",
    "want",
    "need",
    "i",
    "ng",
    "na",
    "may",
    "sa",
    "ko",
    "mo",
    "nga",
    "po",
    "yung",
    "ang",
    "ito",
    "itong",
    "ako",
    "to",
    "isang",
    "para",
    "mga",
    "natin",
    "namin",
];

pub(super) fn read(text: &str) -> Read {
    // "[00:12.4] La la la" is sung. Who sings it and an empty moment between two lines are not.
    let sung = |line: &str| {
        let line = line.trim().strip_prefix('[')?;
        let (time, words) = line.split_once(']')?;
        let timed = time.starts_with(|c: char| c.is_ascii_digit());
        timed.then(|| !words.trim().is_empty())
    };
    let timed = text.lines().any(|line| sung(line).is_some());
    let lines = text.lines().filter(|line| match timed {
        true => sung(line) == Some(true),
        false => !line.trim().is_empty(),
    });
    let lines = lines.count();
    let words = text.split_whitespace().count();
    let mut read = Read {
        words,
        lines,
        short: words > 0
            && text
                .lines()
                .all(|line| line.split_whitespace().count() <= 8),
        timed,
        ..Read::default()
    };
    // A request is one breath long; a script is not.
    if words == 0 || words > 30 || lines > 1 || sentences(text) > 2 {
        return read;
    }
    let mut said = plain(text);
    let begins = |asks: &[&str]| asks.iter().any(|ask| said.starts_with(&format!(" {ask} ")));
    let kind = KINDS.iter().find(|(name, _)| holds(&said, name));
    let mut kind = kind.map(|(_, kind)| *kind);
    // "Make shorts from my podcast" wants shorts, not a podcast.
    let any = |names: &[&str]| names.iter().any(|name| holds(&said, name));
    let told = matches!(
        kind,
        None | Some(VideoKind::Podcast | VideoKind::TalkingHeadShort | VideoKind::TalkingHeadLong)
    );
    let several = told && any(SEVERAL) && any(LONG);
    if several {
        kind = Some(VideoKind::Clips);
    }
    read.wish = begins(ASKS) || kind.is_some() && (words <= 6 || begins(MAY_ASK));
    if !read.wish {
        return read;
    }
    read.kind = kind;
    read.shape = SHAPES
        .iter()
        .find(|(name, _)| holds(&said, name))
        .map(|(_, shape)| *shape);
    let names = KINDS.iter().map(|(name, _)| *name);
    let names = names.chain(SHAPES.iter().map(|(name, _)| *name));
    for name in names.chain(ASKS.iter().chain(MAY_ASK).copied()) {
        said = said.replace(&format!(" {name} "), " ");
    }
    if several {
        for name in LONG {
            said = said.replace(&format!(" {name} "), " ");
        }
    }
    if matches!(read.kind, Some(VideoKind::Vlog | VideoKind::Promo))
        && MUSIC.iter().any(|music| holds(&said, music))
        && let Some((name, mood)) = MOODS.iter().find(|(name, _)| holds(&said, name))
    {
        read.mood = Some(*mood);
        for name in MUSIC.iter().chain([name]) {
            said = said.replace(&format!(" {name} "), " ");
        }
    }
    read.more = said.split_whitespace().any(|word| !SMALL.contains(&word));
    read
}

/// The text of a file as it stands in the box. What a file of lyrics says about the song, as in
/// "[ar:Joplin]", is not sung.
pub(super) fn of_a_file(text: String) -> String {
    let about = |line: &str| {
        let line = line.trim();
        line.starts_with('[') && line.ends_with(']') && !line[1..].starts_with(char::is_numeric)
    };
    if !read(&text).timed {
        return text;
    }
    let sung: Vec<_> = text.lines().filter(|line| !about(line)).collect();
    sung.join("\n")
}

fn holds(said: &str, name: &str) -> bool {
    said.contains(&format!(" {name} "))
}

/// Lower case, one space around every word, no signs but the one in "9:16".
fn plain(text: &str) -> String {
    let mut out = String::from(" ");
    for word in text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != ':' && c != '\'')
        .map(|word| word.trim_matches([':', '\'']))
        .filter(|word| !word.is_empty())
    {
        out.push_str(word);
        out.push(' ');
    }
    out
}

fn sentences(text: &str) -> usize {
    let ends = |word: &&str| word.ends_with(['.', '!', '?', '…']);
    let closed = text.split_whitespace().filter(ends).count();
    let open = text.trim_end().ends_with(['.', '!', '?', '…']);
    closed + usize::from(!open)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorts_out_of_something_long_are_clips() {
        for (text, more) in [
            ("make shorts from my podcast", false),
            ("Pwede bang gumawa ka ng clips sa interview ko?", true),
            ("bigyan mo ako ng best moments", false),
            ("gupitin mo sa mga reels itong livestream ko", false),
            ("kunin mo yung mga magagandang parte ng video", false),
            ("find the best parts of this talk with big captions", true),
        ] {
            let read = read(text);
            assert_eq!(
                (read.wish, read.kind),
                (true, Some(VideoKind::Clips)),
                "{text}"
            );
            assert_eq!(read.more, more, "{text}");
        }
        for (text, kind) in [
            ("make a reel from my podcast", VideoKind::Podcast),
            ("make a vlog from these clips and the talk", VideoKind::Vlog),
            ("make youtube shorts", VideoKind::TalkingHeadShort),
        ] {
            assert_eq!(read(text).kind, Some(kind), "{text}");
        }
        let script =
            "Pwede kang magluto ng adobo sa loob ng tatlumpung minuto kung handa na lahat.";
        assert!(!read(script).wish);
    }

    #[test]
    fn a_wish_is_told_from_the_words_of_a_video() {
        for (text, kind, shape, more) in [
            ("make a vlog of my trip", Some(VideoKind::Vlog), None, true),
            (
                "Make a TikTok",
                Some(VideoKind::TalkingHeadShort),
                Some("9:16"),
                false,
            ),
            (
                "travel vlog, 16:9",
                Some(VideoKind::Vlog),
                Some("16:9"),
                false,
            ),
            (
                "Gawin mong reel yung podcast ko",
                Some(VideoKind::Podcast),
                Some("9:16"),
                true,
            ),
            (
                "turn this podcast into short clips",
                Some(VideoKind::Clips),
                None,
                false,
            ),
            ("i-edit mo to", None, None, false),
            (
                "give me the best moments as shorts",
                Some(VideoKind::Clips),
                Some("9:16"),
                false,
            ),
            ("Make it funny. Add big captions!", None, None, true),
        ] {
            let read = read(text);
            assert!(read.wish, "{text}");
            assert_eq!((read.kind, read.shape), (kind, shape), "{text}");
            assert_eq!(read.more, more, "{text}");
        }
        for text in [
            "",
            "Ang lamig ng kape.\nAng init ng umaga.\nKape Kanto.",
            "Alam mo ba na ang mga pusa ay natutulog ng labing-anim na oras sa isang araw?",
            "Make your bed. Drink water. Then open the window. These three habits changed how I \
             start every day, and they take less than five minutes.",
            "Give yourself five minutes every morning, and the whole day gets easier for you.",
            "Most people edit their videos the slow way and never notice how much time they lose",
        ] {
            assert!(!read(text).wish, "{text}");
        }
        // The music of a video that is cut to it is chosen at once, and not asked for again.
        for (text, mood, more) in [
            ("gawa ng vlog na may chill music", Some(Bed::Pads), false),
            ("make a promo with happy music", Some(Bed::Beat), false),
            (
                "gawa ng vlog ng trip namin na may chill music",
                Some(Bed::Pads),
                true,
            ),
            ("make a vlog of our calm trip", None, true),
            ("make a reel with chill music", None, true),
        ] {
            let read = read(text);
            assert_eq!((read.mood, read.more), (mood, more), "{text}");
        }
        let lines = read("One line\n\nTwo lines here");
        assert_eq!((lines.lines, lines.short, lines.timed), (2, true, false));
        let song = read("[ti:Rag]\n[ar:Joplin]\n[00:12.0] La la la\n[00:14.0]\n[00:15.5] Na na");
        assert_eq!((song.lines, song.timed), (2, true));
        let file = "[ti:Rag]\n[00:12.0] La la la\n[00:14.0]\n";
        assert_eq!(of_a_file(file.into()), "[00:12.0] La la la\n[00:14.0]");
        assert_eq!(of_a_file("[Verse]\nHello".into()), "[Verse]\nHello");
    }
}
