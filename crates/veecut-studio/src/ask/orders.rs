//! What a button of the window does, asked for in words: "undo", "export the video", "split it at
//! 0:20". Words that name a kind of thing go where it is picked, and words that want a better video
//! without saying of what get the best next steps.
use veecut_engine::actions::{Open, parse_seconds};

use super::super::{shortcuts::Command, *};
use super::{Change, Says, mind};
use crate::icons::Icon;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum Order {
    Undo,
    Redo,
    Save,
    Export,
    Play,
    PlayAll,
    Pause,
    /// At this time, or at the playhead.
    Split(Option<f64>),
    Duplicate,
    Paste,
    SelectAll,
    /// To this time, which may be past the end.
    Go(f64),
    FullScreen,
    Record,
    AddFiles,
    /// A title at the start.
    Intro,
    /// Clips change places by hand.
    Move,
    /// The box behind the captions goes.
    NoBox,
    WhatWorks,
}

/// Words that change nothing about what is asked for.
const SMALL: &[&str] = &[
    "the", "this", "it", "that", "my", "now", "mo", "yung", "yun", "yan", "ang", "na", "ito",
    "nga", "po", "please", "pls", "plz", "naman", "lang", "just", "ok", "okay", "can", "you",
    "could", "i", "ko", "muna", "there",
];

/// What can stand beside a time.
const TIMES: &[&str] = &["at", "sa", "second", "seconds", "sec", "secs", "segundo"];

const SITES: &[&str] = &[
    "tiktok",
    "youtube",
    "facebook",
    "fb",
    "instagram",
    "ig",
    "yt",
    "reels",
    "shorts",
];

/// What people call the size of a finished video.
const SHARP: &[&str] = &[
    "1080p",
    "1080",
    "720p",
    "4k",
    "2160p",
    "hd",
    "uhd",
    "resolution",
];

/// An order, how it begins, and which other words it may have. With any other word it is a request:
/// "play it backwards" is one, and so is "undo the blur".
type Way = (Order, &'static [&'static str], &'static [&'static str]);

const WAYS: &[Way] = &[
    (
        Order::Undo,
        &[
            "undo",
            "i-undo",
            "iundo",
            "ctrl z",
            "cmd z",
            "revert",
            "go back one step",
            "take back",
            "ibalik sa dati",
            "bawiin",
        ],
        &["last", "change", "edit", "step", "one", "huling", "ginawa"],
    ),
    (
        Order::Redo,
        &["redo", "i-redo", "iredo"],
        &["last", "change", "edit", "step", "one", "again"],
    ),
    (
        Order::Save,
        &["save", "i-save"],
        &["project", "edit", "changes", "work", "progress"],
    ),
    (
        Order::Pause,
        &[
            "pause", "i-pause", "stop", "i-stop", "itigil", "tigil", "ihinto", "hinto", "cancel",
        ],
        &["video", "playing", "playback"],
    ),
    (
        Order::PlayAll,
        &["play", "i-play", "show me"],
        &[
            "video",
            "from",
            "start",
            "beginning",
            "again",
            "whole",
            "all",
            "ulit",
            "mula",
            "simula",
            "umpisa",
            "sa",
        ],
    ),
    (
        Order::Split(None),
        &["split", "i-split", "hatiin", "slice", "i-slice"],
        &[
            "clip", "video", "here", "dito", "playhead", "into", "two", "in", "2", "parts", "sa",
            "at", "dalawa",
        ],
    ),
    (
        Order::Split(None),
        &[
            "cut here",
            "cut clip here",
            "cut video here",
            "putulin dito",
            "i-cut dito",
        ],
        &[],
    ),
    (
        Order::Duplicate,
        &["duplicate", "i-duplicate", "make a copy of", "copy"],
        &[
            "clip", "clips", "title", "sticker", "text", "here", "selected", "song", "sound",
        ],
    ),
    (Order::Paste, &["paste", "i-paste"], &["here", "dito"]),
    (
        Order::SelectAll,
        &["select all", "select everything"],
        &["clips", "of"],
    ),
    (
        Order::Go(0.0),
        &[
            "go to",
            "jump to",
            "skip to",
            "go back to",
            "punta sa",
            "pumunta sa",
        ],
        &["start", "beginning", "umpisa", "simula", "video", "of"],
    ),
    (
        Order::Go(f64::INFINITY),
        &["go to", "jump to", "skip to", "punta sa", "pumunta sa"],
        &["end", "dulo", "video", "of"],
    ),
    (
        Order::FullScreen,
        &[
            "full screen",
            "fullscreen",
            "make full screen",
            "show full screen",
        ],
        &["video"],
    ),
    (
        Order::Record,
        &["record", "i-record", "mag-record"],
        &[
            "voice",
            "a",
            "voice-over",
            "voiceover",
            "over",
            "myself",
            "boses",
            "ng",
            "me",
        ],
    ),
    (
        Order::AddFiles,
        &[
            "import",
            "i-import",
            "upload",
            "i-upload",
            "add files",
            "add a file",
            "add a video",
            "add another video",
            "add a clip",
            "add another clip",
            "add more clips",
            "add more videos",
            "add photos",
            "add more photos",
            "mag-add ng video",
            "magdagdag ng video",
            "dagdagan ng video",
        ],
        &[
            "a", "video", "videos", "clip", "clips", "file", "files", "photo", "photos", "picture",
            "pictures", "new", "another", "more", "from", "computer",
        ],
    ),
    (
        Order::Intro,
        &[
            "add", "make", "put", "create", "lagyan", "maglagay", "gawan", "gawa",
        ],
        &["a", "an", "ng", "intro", "video", "short", "nice"],
    ),
    (
        Order::Move,
        &[
            "swap",
            "reorder",
            "rearrange",
            "change order of",
            "move clip",
            "move clips",
            "ilipat clip",
            "pagpalitin",
            "ipagpalit",
        ],
        &[
            "clip", "clips", "and", "at", "with", "ng", "first", "second", "third", "last",
            "order", "1", "2", "3", "4", "5", "6", "7", "8", "9", "after", "before", "to", "start",
            "end",
        ],
    ),
    (
        Order::NoBox,
        &[
            "remove",
            "delete",
            "hide",
            "cut",
            "turn off",
            "take off",
            "take away",
            "get rid of",
            "no",
            "without",
            "alisin",
            "tanggalin",
            "burahin",
            "walang",
        ],
        &[
            "caption",
            "captions",
            "subtitle",
            "subtitles",
            "text",
            "words",
            "box",
            "boxes",
            "background",
            "black",
            "dark",
            "behind",
            "around",
            "from",
            "of",
            "on",
            "sa",
            "ng",
            "likod",
        ],
    ),
    (
        Order::WhatWorks,
        &[
            "help",
            "help me",
            "tulong",
            "what do",
            "what else do",
            "what are commands",
            "anong kaya gawin",
            "ano kaya gawin",
        ],
        &["do", "here", "with", "app"],
    ),
];

/// What people say who want it better and leave it to VeeCut how.
const BETTER: &[&str] = &[
    "better",
    "engaging",
    "exciting",
    "interesting",
    "viral",
    "nicer",
    "nice",
    "good",
    "improve",
    "polish",
    "enhance",
    "professional",
    "pro",
    "catchy",
    "awesome",
    "amazing",
    "cooler",
    "cool",
    "fun",
    "attractive",
    "boring",
    "wow",
    "spice",
    "gandahan",
    "gandahin",
    "pagandahin",
    "maganda",
    "gumanda",
    "ayusin",
    "bongga",
    "astig",
    "nakakaaliw",
    "malupit",
    "pasikat",
    "sumikat",
];

/// What such words may stand beside. A thing by its name, such as the captions, is a request of its
/// own.
const VAGUE: &[&str] = &[
    "make",
    "more",
    "a",
    "bit",
    "little",
    "even",
    "much",
    "lot",
    "video",
    "vid",
    "edit",
    "clip",
    "reel",
    "tiktok",
    "short",
    "whole",
    "look",
    "looks",
    "looking",
    "feel",
    "less",
    "not",
    "so",
    "too",
    "very",
    "really",
    "up",
    "go",
    "to",
    "be",
    "is",
    "and",
    "at",
    "for",
    "me",
    "how",
    "do",
    "i",
    "mas",
    "pa",
    "ng",
    "nyo",
    "niyo",
    "gawing",
    "gawin",
    "mong",
    "natin",
    "nating",
    "gawan",
    "hindi",
    "wag",
    "para",
    "konti",
    "sana",
    "sobrang",
    "yong",
    "'to",
    "something",
    "do",
    "help",
];

fn plain(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, ':' | '\'' | '-' | '.' | '+'))
        .map(|word| word.trim_matches([':', '\'', '-', '.']))
        .filter(|word| !word.is_empty() && !SMALL.contains(word))
        .map(str::to_owned)
        .collect()
}

/// The words after `begin`, when `said` begins with it.
fn after<'a>(said: &'a [String], begin: &str) -> Option<&'a [String]> {
    let mut rest = said;
    for word in begin.split(' ').filter(|word| !SMALL.contains(word)) {
        rest = rest.strip_prefix(&[word.to_owned()][..])?;
    }
    Some(rest)
}

/// The order `text` is, all of it.
pub(super) fn read(text: &str) -> Option<Order> {
    let said = plain(text);
    let word = |word: &&str| said.iter().any(|said| said == word);
    let first = said.first()?.as_str();
    // The window of an export has the kinds, sizes and parts people name with it.
    let exports = ["export", "i-export", "iexport", "render", "i-render"].contains(&first);
    let keeps = ["save", "i-save", "download", "i-download"].contains(&first)
        && ["video", "mp4", "computer", "desktop", "phone", "gallery"]
            .iter()
            .any(|w| word(w))
        && !["audio", "sound", "music", "free", "project"]
            .iter()
            .any(|w| word(w));
    let posts = ["post", "i-post", "upload", "i-upload", "share", "i-share"].contains(&first)
        && SITES.iter().any(word);
    // How sharp the video is gets chosen there too: "make it 1080p".
    let sharp = |word: &String| SHARP.contains(&word.as_str());
    let sharper = said.iter().any(sharp)
        && said
            .iter()
            .all(|word| sharp(word) || VAGUE.contains(&word.as_str()) || word == "in");
    if exports || keeps || posts || sharper {
        return Some(Order::Export);
    }
    WAYS.iter().find_map(|(order, begins, others)| {
        let rest = begins.iter().find_map(|begin| after(&said, begin))?;
        let takes_time = matches!(order, Order::Split(_) | Order::Go(_));
        let time = |word: &String| parse_seconds(word).filter(|_| takes_time && word != "2");
        let mut at = None;
        for word in rest {
            match time(word) {
                Some(seconds) if at.is_none() => at = Some(seconds),
                None if others.contains(&word.as_str()) => {}
                None if takes_time && TIMES.contains(&word.as_str()) => {}
                _ => return None,
            }
        }
        match (*order, at) {
            (Order::Split(_), at) => Some(Order::Split(at)),
            (Order::Go(_), Some(at)) => Some(Order::Go(at)),
            // "Go to the" is not over yet.
            (Order::Go(_), None) if rest.is_empty() => None,
            (Order::Intro, _) if !rest.iter().any(|word| word == "intro") => None,
            (Order::NoBox, _) if !names_box(rest) => None,
            (Order::PlayAll, _) if rest.iter().all(|word| word == "video") => Some(Order::Play),
            (order, _) => Some(order),
        }
    })
}

/// Whether `words` are about the box behind captions, and not all that is behind somebody.
fn names_box(words: &[String]) -> bool {
    let has = |wanted: &[&str]| words.iter().any(|word| wanted.contains(&word.as_str()));
    has(&["box", "boxes"])
        || has(&["background"]) && has(&["caption", "captions", "subtitle", "subtitles"])
}

/// The order a longer request ends with, and the words before it: "cut the pauses and export it".
pub(super) fn tail(text: &str) -> Option<(&str, Order)> {
    const JOINS: [&str; 7] = [
        " and ", " then ", " tapos ", " saka ", " at ", " after ", ", ",
    ];
    let lower = text.to_ascii_lowercase();
    let joins = JOINS.iter();
    let (at, end) = joins
        .filter_map(|join| lower.rfind(join).map(|at| (at, at + join.len())))
        .max()?;
    let order = read(&text[end..]).filter(|order| {
        matches!(
            order,
            Order::Export | Order::Save | Order::PlayAll | Order::Play
        )
    })?;
    let mut before = text[..at].trim_end_matches([',', ' ']);
    for join in [" and", " then"] {
        before = before.strip_suffix(join).unwrap_or(before);
    }
    Some((before, order))
}

/// Whether `text` wants a better video and says nothing about how.
pub(in crate::app) fn vague(text: &str) -> bool {
    let said = plain(text);
    said.iter().any(|word| BETTER.contains(&word.as_str()))
        && said
            .iter()
            .all(|word| BETTER.contains(&word.as_str()) || VAGUE.contains(&word.as_str()))
}

/// Where to go for words that only name what is to be picked: "change the caption style".
pub(in crate::app) fn to_pick(text: &str) -> Option<Open> {
    const CHOOSE: &[&str] = &[
        "change",
        "choose",
        "pick",
        "add",
        "put",
        "use",
        "try",
        "want",
        "show",
        "me",
        "a",
        "an",
        "some",
        "new",
        "another",
        "other",
        "different",
        "of",
        "for",
        "on",
        "in",
        "palitan",
        "palit",
        "lagyan",
        "lagay",
        "maglagay",
        "ibang",
        "ibahin",
        "ng",
        "sa",
        "mga",
    ];
    let said = plain(text);
    let named = said.iter().map(String::as_str);
    let named: Vec<_> = named.filter(|word| !CHOOSE.contains(word)).collect();
    let captions = |word: &str| ["caption", "captions", "subtitle", "subtitles"].contains(&word);
    let style = |word: &str| ["style", "styles", "design", "look"].contains(&word);
    let font = |word: &str| ["font", "fonts"].contains(&word);
    match named[..] {
        ["sticker" | "stickers" | "emoji" | "emojis"] => Some(Open::Stickers),
        ["filter" | "filters"] => Some(Open::Filters),
        ["effect" | "effects"] => Some(Open::Effects),
        [word] if font(word) => Some(Open::Font),
        [a, b] if captions(a) && style(b) || style(a) && captions(b) => Some(Open::CaptionStyles),
        [a, b] if captions(a) && font(b) || font(a) && captions(b) => Some(Open::Font),
        _ => None,
    }
}

/// The end of the video that `text` is about: "fade out at the end".
pub(in crate::app) fn which_end(text: &str) -> Option<f64> {
    let said = plain(text);
    let one_of = |words: &[&str]| said.iter().any(|word| words.contains(&word.as_str()));
    if one_of(&["end", "ending", "outro", "dulo", "huli"]) {
        Some(f64::INFINITY)
    } else {
        one_of(&["start", "beginning", "intro", "simula", "umpisa"]).then_some(0.0)
    }
}

/// Where the thing is picked that an action needs. The ones without have words or a file to give.
pub(super) fn picked_in(action: &str) -> Option<Open> {
    Some(match action {
        "add_sticker" => Open::Stickers,
        "filter" => Open::Filters,
        "effect" => Open::Effects,
        "caption_style" => Open::CaptionStyles,
        _ => return None,
    })
}

/// What a button that goes there says, and its icon.
pub(super) fn place(open: Open) -> (Icon, &'static str) {
    match open {
        Open::Stickers => (Icon::STICKER, "Stickers"),
        Open::Filters => (Icon::PALETTE, "Filters"),
        Open::Effects => (Icon::MAGIC_WAND, "Effects"),
        Open::CaptionStyles => (Icon::CLOSED_CAPTIONING, "Caption styles"),
        Open::Meter => (Icon::TEXT_T, "Progress bar"),
        Open::Font => (Icon::TEXT_T, "Font"),
        Open::Fade => (Icon::MAGIC_WAND, "Fade in and out"),
        Open::Rotate => (Icon::ARROW_CLOCKWISE, "Turn the clip"),
    }
}

impl Order {
    /// As the first row of the list has it.
    pub(super) fn words(self) -> String {
        let clock = crate::timeline::format_clock;
        match self {
            Order::Undo => "Undo".into(),
            Order::Redo => "Redo".into(),
            Order::Save => "Save".into(),
            Order::Export => "Export".into(),
            Order::Play => "Play".into(),
            Order::PlayAll => "Play from the start".into(),
            Order::Pause => "Pause".into(),
            Order::Split(None) => "Split here".into(),
            Order::Split(Some(at)) => format!("Split at {}", clock(at)),
            Order::Duplicate => "Duplicate".into(),
            Order::Paste => "Paste".into(),
            Order::SelectAll => "Select everything".into(),
            Order::Go(at) if at.is_infinite() => "Go to the end".into(),
            Order::Go(at) => format!("Go to {}", clock(at)),
            Order::FullScreen => "Full screen".into(),
            Order::Record => "Record a voice-over".into(),
            Order::AddFiles => "Add files".into(),
            Order::Intro => "Title at the start…".into(),
            Order::Move => "Move clips".into(),
            Order::NoBox => "Captions without a box".into(),
            Order::WhatWorks => "Everything VeeCut can do".into(),
        }
    }

    pub(super) fn icon(self) -> Icon {
        match self {
            Order::Undo => Icon::ARROW_U_UP_LEFT,
            Order::Redo => Icon::ARROW_U_UP_RIGHT,
            Order::Save => Icon::CLOUD_CHECK,
            Order::Export => Icon::EXPORT,
            Order::Play | Order::PlayAll => Icon::PLAY,
            Order::Pause => Icon::PAUSE,
            Order::Split(_) => Icon::SCISSORS,
            Order::Duplicate | Order::Paste => Icon::COPY,
            Order::SelectAll => Icon::SELECTION,
            Order::Go(_) => Icon::TIMER,
            Order::FullScreen => Icon::CORNERS_OUT,
            Order::Record => Icon::MICROPHONE,
            Order::AddFiles => Icon::FOLDER_OPEN,
            Order::Intro => Icon::TEXT_T,
            Order::Move => Icon::SELECTION,
            Order::NoBox => Icon::CLOSED_CAPTIONING,
            Order::WhatWorks => Icon::LIST,
        }
    }
}

impl Studio {
    /// The order in the box, which VeeCut's own edits do not know.
    pub(in crate::app) fn order(&self) -> Option<Order> {
        if self.note_draft.section.is_some() || self.here().is_some() {
            return None;
        }
        let project = &self.document.as_ref()?.project;
        let words = self.services.prompt.trim();
        read(&mind::plain_words(words, &self.note_draft.things, project)?)
    }

    /// Does the order in the box: the words are done with, and what they were about stays selected.
    pub(in crate::app) fn obey(&mut self, order: Order, ctx: &egui::Context) {
        let about = self.document.as_ref().and_then(|doc| {
            let thing = self.note_draft.things.first()?;
            thing.at(&doc.project)
        });
        let mut items = self.note_draft.items();
        items.extend(self.scope_items());
        self.words_done(ctx);
        if let Some(at) = about {
            self.seek(at);
        }
        if !items.is_empty() {
            self.selection = items.into_iter().collect();
        }
        self.do_order(order, ctx);
    }

    /// The words in the box led somewhere: they go, with what they pointed at.
    pub(in crate::app) fn words_done(&mut self, ctx: &egui::Context) {
        self.services.prompt.clear();
        self.note_draft = Draft::default();
        self.ask.emptied();
        self.ask.says = None;
        self.ask.close(ctx);
    }

    fn step_count(&self) -> u64 {
        self.document.as_ref().map_or(0, |doc| doc.revision)
    }

    pub(in crate::app) fn do_order(&mut self, order: Order, ctx: &egui::Context) {
        let before = self.step_count();
        match order {
            Order::Undo | Order::Redo => {
                let redo = order == Order::Redo;
                let (does, other, done, none) = if redo {
                    (
                        Command::Redo,
                        Command::Undo,
                        "Done again",
                        "Nothing to redo",
                    )
                } else {
                    (Command::Undo, Command::Redo, "Undone", "Nothing to undo")
                };
                let back = |studio: &Self| {
                    let rows = studio.notes.rows.iter();
                    rows.filter(|note| note.state == notes::State::Undone)
                        .count()
                };
                let requests = back(self);
                self.run_command(does, ctx);
                if self.step_count() == before {
                    self.say_here(none, "");
                } else if back(self) == requests {
                    self.say_did(done, other);
                }
            }
            Order::Save => self.run_command(Command::Save, ctx),
            Order::Export => self.open_export(),
            Order::Play | Order::PlayAll => {
                if self.playback.playing {
                    self.toggle_play(ctx);
                }
                if order == Order::PlayAll {
                    self.seek(0.0);
                }
                self.toggle_play(ctx);
            }
            Order::Pause if self.services.agent_busy || self.ask.run.is_some() => {
                self.stop_request();
            }
            Order::Pause => {
                if self.playback.playing {
                    self.toggle_play(ctx);
                } else {
                    self.say_here("Nothing is playing", "");
                }
            }
            Order::Split(at) => {
                if let Some(at) = at {
                    self.seek(at);
                }
                // What is selected elsewhere is not what "here" is about.
                let here = self.playhead;
                let under = |id: &String| {
                    let doc = self.document.as_ref();
                    let item = doc.and_then(|doc| doc.project.item(id));
                    item.is_some_and(|item| item.start < here && here < item.end())
                };
                if !self.selection.iter().any(under) {
                    self.selection.clear();
                }
                self.run_command(Command::Split, ctx);
                if self.step_count() != before {
                    let at = crate::timeline::format_clock(self.playhead);
                    self.hush();
                    self.say_did(format!("Split at {at}"), Command::Undo);
                }
            }
            Order::Duplicate => self.do_to_clip(Command::Duplicate, "Duplicated", ctx),
            Order::Paste if self.clipboard.is_empty() => {
                self.say_here("Nothing to paste", "Copy something on the timeline first.");
            }
            Order::Paste => self.do_to_clip(Command::Paste, "Pasted", ctx),
            Order::SelectAll => self.run_command(Command::SelectAll, ctx),
            Order::Go(at) => self.seek(at),
            Order::FullScreen => self.run_command(Command::ExpandPreview, ctx),
            Order::Record => {
                self.browse.tab = Tab::Audio;
                self.browse.audio.part = browse::audio::Part::Record;
                self.say_here("Press the red button to record", "It is at the left.");
            }
            Order::AddFiles => {
                self.browse.tab = Tab::Media;
                self.browse.media.part = media::Part::Files;
                self.say_here("Drop your files on the left", "Or press Import there.");
            }
            Order::Intro => {
                self.seek(0.0);
                self.browse.tab = Tab::Text;
                self.browse.texts.part = browse::text::Part::Titles;
                self.say_here("Pick a title", "It goes in at the start.");
            }
            Order::Move => {
                self.say_here(
                    "Drag a clip to its new place",
                    "The others make room for it.",
                );
            }
            Order::NoBox => {
                let doc = self.document.as_ref();
                let captions = doc.map(|doc| &doc.project.captions);
                if captions.is_some_and(|captions| captions.boxed) {
                    let off = Op::Set {
                        path: "/captions/boxed".into(),
                        value: json!(false),
                    };
                    if self.apply(vec![off]) {
                        self.say_did("Captions without a box", Command::Undo);
                    }
                } else if captions.is_some_and(|captions| captions.mode == CaptionMode::Pills) {
                    // The color behind some words belongs to the style.
                    self.open_place(Open::CaptionStyles, ctx);
                } else {
                    self.say_here("The captions have no box", "");
                }
            }
            Order::WhatWorks => self.open_actions(ctx),
        }
    }

    /// Runs a button's edit on what is selected, else on the clip under the playhead.
    fn do_to_clip(&mut self, command: Command, done: &str, ctx: &egui::Context) {
        let before = self.step_count();
        if self.selection.is_empty() && command != Command::Paste {
            self.run_command(Command::SelectClip, ctx);
        }
        self.run_command(command, ctx);
        if self.step_count() != before {
            self.say_did(done, Command::Undo);
        }
    }

    /// Goes to where a thing is picked, with the clip or the caption at the playhead ready for it.
    pub(in crate::app) fn open_place(&mut self, place: Open, ctx: &egui::Context) {
        self.expanded_preview = false;
        let at = crate::timeline::format_clock(self.playhead);
        match place {
            Open::Stickers => {
                self.browse.tab = Tab::Stickers;
                self.say_here("Pick a sticker", format!("It goes in at {at}."));
            }
            Open::Filters => {
                self.browse.tab = Tab::Looks;
                self.browse.looks.part = looks::Part::Filters;
                self.say_here("Pick a filter", "Press one to see it on your video.");
            }
            Open::Effects => {
                self.browse.tab = Tab::Effects;
                self.say_here("Pick an effect", format!("It starts at {at}."));
            }
            Open::CaptionStyles => {
                self.browse.tab = Tab::Captions;
                self.browse.captions.go_to("styles", String::new());
                self.say_here("Pick a caption style", "Press one to see it on your words.");
            }
            Open::Meter => {
                self.browse.tab = Tab::Text;
                self.browse.texts.find("Meter");
                self.say_here("Press Meter to add it", format!("It goes in at {at}."));
            }
            Open::Font => self.show_font(),
            Open::Fade => {
                if self.pick_clip() {
                    self.inspector.show_motion();
                    self.say_here(
                        "Pick Fade at the right",
                        "In is how it comes, Out how it goes.",
                    );
                }
            }
            Open::Rotate => {
                if self.pick_clip() {
                    self.do_to_clip(Command::Turn, "Turned to the right", ctx);
                }
            }
        }
    }

    /// Selects the clip under the playhead unless one is selected. False when there is none.
    fn pick_clip(&mut self) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let is_clip = |id: &String| {
            let found = doc.project.find(id).map(|(track, item)| {
                let track = &doc.project.tracks[track];
                track.kind != TrackKind::Audio && track.items[item].clip().is_some()
            });
            found == Some(true)
        };
        if self.selection.len() == 1 && self.selection.iter().all(is_clip) {
            return true;
        }
        let here = doc.project.main_at(self.playhead);
        let last = || doc.project.main().items.last();
        let Some(id) = here
            .map(|(_, item)| item)
            .or_else(last)
            .map(|item| item.id.clone())
        else {
            self.say_here("No clip here", "Move the playhead onto one first.");
            return false;
        };
        self.selection = HashSet::from([id]);
        true
    }

    /// The letters of the selected title, or of all captions.
    fn show_font(&mut self) {
        let Some(doc) = &self.document else { return };
        let is_text = |id: &String| {
            let item = doc.project.item(id);
            item.is_some_and(|item| matches!(item.body, ItemBody::Text(_)))
        };
        if self.selection.len() == 1 && self.selection.iter().all(is_text) {
            self.inspector.show_font(false);
            self.say_here("Choose a font at the right", "");
            return;
        }
        let items = |kind| {
            let tracks = doc
                .project
                .tracks
                .iter()
                .filter(move |track| track.kind == kind);
            tracks.flat_map(|track| &track.items)
        };
        let near = |item: &&Item| (item.start - self.playhead).abs();
        let page = items(TrackKind::Captions).min_by(|a, b| near(a).total_cmp(&near(b)));
        let title = || items(TrackKind::Text).min_by(|a, b| near(a).total_cmp(&near(b)));
        if let Some(id) = page.map(|page| page.id.clone()) {
            self.selection = HashSet::from([id]);
            self.browse.tab = Tab::Captions;
            self.browse.captions.go_to("styles", String::new());
            self.inspector.show_font(true);
            self.say_here("Choose the font at the right", "It is for all captions.");
        } else if let Some(id) = title().map(|title| title.id.clone()) {
            self.selection = HashSet::from([id]);
            self.inspector.show_font(false);
            self.say_here("Choose a font at the right", "");
        } else {
            self.browse.tab = Tab::Text;
            self.say_here("Add a text first", "Its font is at the right then.");
        }
    }

    /// Says over the box where to go on.
    fn say_here(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        self.ask.says = Some(Says::Did(Change {
            title: title.into(),
            detail: detail.into(),
            hint: true,
            ..Change::default()
        }));
    }

    /// Says what a button did, with the way back.
    fn say_did(&mut self, title: impl Into<String>, back: Command) {
        self.ask.says = Some(Says::Did(Change {
            title: title.into(),
            back: Some(back),
            ..Change::default()
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_is_known_by_its_words_and_a_request_is_left_alone() {
        use Order::*;
        for (words, order) in [
            ("undo", Undo),
            ("Undo that please!", Undo),
            ("undo the last change", Undo),
            ("ibalik mo sa dati", Undo),
            ("redo", Redo),
            ("export the video", Export),
            ("i-export mo na", Export),
            ("export it in 4k for TikTok", Export),
            ("save the video to my computer", Export),
            ("post this on tiktok", Export),
            ("save", Save),
            ("i-save mo muna", Save),
            ("play", Play),
            ("play the video", Play),
            ("play it from the start", PlayAll),
            ("pause", Pause),
            ("stop", Pause),
            ("split the clip here", Split(None)),
            ("hatiin mo dito", Split(None)),
            ("split it in two", Split(None)),
            ("cut the clip here", Split(None)),
            ("split at 0:20", Split(Some(20.0))),
            ("hatiin mo sa 12 seconds", Split(Some(12.0))),
            ("duplicate this clip", Duplicate),
            ("go to 1:05", Go(65.0)),
            ("go to the end", Go(f64::INFINITY)),
            ("punta sa umpisa", Go(0.0)),
            ("full screen", FullScreen),
            ("record my voice", Record),
            ("add another clip", AddFiles),
            ("lagyan mo ng intro", Intro),
            ("add an intro", Intro),
            ("swap clip 1 and clip 2", Move),
            ("remove the caption box", NoBox),
            ("alisin mo yung black background ng captions", NoBox),
            ("gawin mo ng 1080p", Export),
            ("make the video HD", Export),
            ("import a video", AddFiles),
            ("what can you do?", WhatWorks),
            ("help", WhatWorks),
        ] {
            assert_eq!(read(words), Some(order), "{words}");
        }
        for words in [
            "",
            "undo the blur",
            "undo everything",
            "play it backwards",
            "play it slower",
            "split screen with earth.jpg",
            "split the audio",
            "stop the music at 0:20",
            "cut the pauses",
            "copy the style of my last video",
            "save the audio only",
            "download free music",
            "go to",
            "go faster",
            "add a video of the moon",
            "record scratch sound",
            "add a title",
            "remove the captions",
            "remove the background",
            "add an intro that says Hello",
            "move the captions up",
            "make it 45 seconds",
            "help me cut the boring parts",
        ] {
            assert_eq!(read(words), None, "{words}");
        }
    }

    #[test]
    fn an_order_at_the_end_waits_for_what_comes_before_it() {
        for (words, before) in [
            ("cut the pauses and export it", "cut the pauses"),
            ("cut the pauses, then export", "cut the pauses"),
            (
                "add music and captions and then export the video",
                "add music and captions",
            ),
            ("cut the pauses tapos i-export mo", "cut the pauses"),
        ] {
            assert_eq!(tail(words), Some((before, Order::Export)), "{words}");
        }
        assert_eq!(tail("export and cut the pauses"), None);
        assert_eq!(tail("undo"), None);
    }

    #[test]
    fn a_thing_that_is_only_named_is_picked_by_hand() {
        for (words, place) in [
            ("add a sticker", Some(Open::Stickers)),
            ("lagyan mo ng sticker", Some(Open::Stickers)),
            ("change the caption style", Some(Open::CaptionStyles)),
            (
                "palitan mo yung style ng captions",
                Some(Open::CaptionStyles),
            ),
            ("add a filter", Some(Open::Filters)),
            ("change the font", Some(Open::Font)),
            ("add a heart sticker", None),
            ("bigger captions", None),
            ("change it", None),
        ] {
            assert_eq!(to_pick(words), place, "{words}");
        }
    }

    #[test]
    fn a_better_video_is_vague_and_better_captions_are_not() {
        for words in [
            "make it more engaging",
            "make it better",
            "make this video go viral",
            "gandahan mo pa",
            "make it less boring pls",
            "mas maganda sana",
            "gawin mong mas exciting yung video",
        ] {
            assert!(vague(words), "{words}");
        }
        for words in [
            "make it",
            "make it shorter",
            "better captions",
            "make the music better",
            "gandahan mo yung captions",
            "cut the boring parts",
        ] {
            assert!(!vague(words), "{words}");
        }
    }
}
