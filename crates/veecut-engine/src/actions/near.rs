//! What VeeCut says to words it did not understand: what is wrong with them, or the closest it has,
//! in words that work in this edit, and why it leaves a thing alone that no action does.

use std::collections::BTreeSet;

use super::understand::{
    Lexeme, PATTERNS, Reader, Slot, corrected, distance, kind_of, lex, meanings, understand,
};
use super::words::COLORS;
use super::{Action, Inputs, Match, Scene, clock, cuts, find};
use crate::project::{AssetKind, AssetRole, SCENERY, VideoKind};

/// What comes closest to words VeeCut did not understand.
#[derive(Clone, Debug, Default)]
pub struct Closest {
    /// Why it does not do that, when it knows.
    pub why: Option<String>,
    /// Something in the words is wrong or missing, so an agent could not do it either.
    pub mistake: bool,
    /// Where in the app it is.
    pub open: Option<Open>,
    /// What does it outside of the actions: the command, and the MCP tool.
    pub command: Option<(&'static str, &'static str)>,
    /// What to say instead, best first, when that is clear. All of it works in this edit.
    pub say: Vec<String>,
    /// How to ask for the closest action, with a name or a time of ours in place of theirs.
    pub like: Option<String>,
    /// The closest actions, best first. Empty when nothing is close.
    pub actions: Vec<&'static Action>,
}

/// A place in the app to pick something, or to do what no action does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Stickers,
    Filters,
    Effects,
    CaptionStyles,
    /// The progress bar, under Text.
    Meter,
    /// The letters of the captions and the line around them.
    Font,
    /// How a clip comes on and goes off, under Motion.
    Fade,
    /// Turns a clip by a quarter.
    Rotate,
}

struct Gap {
    /// One word or phrase of each group is there when somebody asks for it.
    words: &'static [&'static [&'static str]],
    /// Also shown in the app, so it names no command.
    why: &'static str,
    open: Option<Open>,
    command: Option<(&'static str, &'static str)>,
    /// The closest thing that works, word for word. May be empty.
    say: &'static str,
}

/// A gap that nothing fills.
const NOTHING: Gap = Gap {
    words: &[],
    why: "",
    open: None,
    command: None,
    say: "",
};

const CAPTIONS: &[&str] = &[
    "caption",
    "captions",
    "subtitle",
    "subtitles",
    "text",
    "letters",
];
const MUSIC: &[&str] = &[
    "music",
    "musik",
    "song",
    "beat",
    "kanta",
    "tugtog",
    "soundtrack",
];
const TAKE_OUT: &[&str] = &[
    "remove",
    "erase",
    "delete",
    "hide",
    "cover",
    "tanggalin",
    "alisin",
    "burahin",
    "takpan",
    "get rid of",
    "take out",
    "take off",
];
const FADE: &[&str] = &["fade", "fades", "fade-in", "fade-out"];

/// What people ask for that no action does.
const GAPS: &[Gap] = &[
    Gap {
        words: &[
            &["find another", "palitan"],
            &["picture", "photo", "image", "litrato"],
        ],
        why: "VeeCut can add a picture, but it can't replace this one with a different search result.",
        ..NOTHING
    },
    Gap {
        words: &[FADE, MUSIC],
        why: "Music fades out at the end by itself.",
        ..NOTHING
    },
    Gap {
        words: &[
            MUSIC,
            &[
                "when they talk",
                "when he talks",
                "when she talks",
                "pag nagsasalita",
            ],
        ],
        why: "Music gets quieter by itself while somebody talks.",
        say: "lower the music",
        ..NOTHING
    },
    Gap {
        words: &[
            &["voice", "boses"],
            &[
                "man", "woman", "male", "female", "guy", "girl", "lalaki", "babae", "lalake",
            ],
        ],
        why: "VeeCut can't swap the voice of a finished video, only make it deeper or higher.",
        say: "make my voice deeper",
        ..NOTHING
    },
    Gap {
        words: &[
            &["blur", "i-blur", "censor", "pixelate"],
            &["face", "faces", "mukha", "plate", "plates"],
        ],
        why: "A blur stays in one place here, so it can't follow a face.",
        ..NOTHING
    },
    Gap {
        words: &[&["progress bar", "progressbar", "loading bar"]],
        why: "A progress bar is in the app under Text: add a Meter there.",
        open: Some(Open::Meter),
        ..NOTHING
    },
    Gap {
        words: &[
            FADE,
            &[
                "in",
                "out",
                "black",
                "white",
                "clip",
                "clips",
                "video",
                "picture",
                "end",
                "ending",
                "start",
                "beginning",
                "intro",
                "outro",
                "dulo",
                "simula",
                "umpisa",
            ],
        ],
        why: "A clip fades in and out in the app: select it and look under Motion.",
        open: Some(Open::Fade),
        ..NOTHING
    },
    Gap {
        words: &[&[
            "translate",
            "translation",
            "translated",
            "isalin",
            "i-translate",
        ]],
        why: "VeeCut can't translate by itself. Translate, under Captions, asks an AI agent.",
        ..NOTHING
    },
    Gap {
        words: &[&["outline", "outlines", "border", "stroke"], CAPTIONS],
        why: "The outline is in the app, in the card of the captions. A style brings its own.",
        open: Some(Open::Font),
        say: "bold pop captions",
        ..NOTHING
    },
    Gap {
        words: &[&["font", "fonts", "typeface"]],
        why: "The font is in the app, in the card of the captions. A style brings its own.",
        open: Some(Open::Font),
        say: "handwritten captions",
        ..NOTHING
    },
    Gap {
        words: &[TAKE_OUT, &["watermark", "logo", "object", "person", "tao"]],
        why: "VeeCut can blur a spot, but not take a thing out of the picture.",
        say: "blur the top right corner",
        ..NOTHING
    },
    Gap {
        words: &[&[
            "eyebag",
            "eyebags",
            "eye bags",
            "dark circles",
            "bags under",
        ]],
        why: "VeeCut has nothing for eyebags alone. Smoothing the skin makes them softer.",
        say: "smooth my skin",
        ..NOTHING
    },
    Gap {
        words: &[
            &[
                "scary",
                "spooky",
                "creepy",
                "horror",
                "suspense",
                "nakakatakot",
            ],
            MUSIC,
        ],
        why: "The one dark track by VeeCut is “Night forest”. A song of yours goes in by its file name.",
        say: "add night forest music",
        ..NOTHING
    },
    Gap {
        words: &[&["dramatic", "epic", "sad", "romantic", "malungkot"], MUSIC],
        why: "Music by VeeCut is calm, gentle or upbeat. Audio in the app finds free sad and epic songs.",
        say: "add calm music",
        ..NOTHING
    },
    Gap {
        words: &[&["zoom", "i-zoom"], &["face", "mukha"]],
        why: "A zoom needs a moment, such as “zoom in at 0:05”. A crop stays close all the time.",
        say: "crop to my face",
        ..NOTHING
    },
    Gap {
        words: &[&["rotate", "i-rotate", "turn sideways"]],
        why: "Rotate is in the app, over the timeline. It turns a clip by a quarter.",
        open: Some(Open::Rotate),
        ..NOTHING
    },
    Gap {
        words: &[&["zoom out", "zoom it out", "i-zoom out"]],
        why: "VeeCut only zooms in. Without the zooms the whole picture shows.",
        say: "remove the zooms",
        ..NOTHING
    },
    Gap {
        words: &[&["cut here", "cut it here", "putulin dito", "putulin mo dito"]],
        why: "Say how much goes. Split, over the timeline, only makes two clips of one.",
        say: "cut 2 seconds here",
        ..NOTHING
    },
    Gap {
        words: &[&[
            "split here",
            "split this",
            "split it",
            "split at",
            "split the clip",
            "split the video",
            "hatiin",
        ]],
        why: "Split is over the timeline. It takes nothing out.",
        ..NOTHING
    },
    Gap {
        words: &[
            &["slower", "bagalan", "mabagal", "longer", "fewer"],
            &["cuts", "cut", "shot", "shots", "clips", "palit", "putol"],
        ],
        why: "VeeCut makes cuts faster, not slower. For fewer of them, delete a clip.",
        ..NOTHING
    },
    Gap {
        words: &[
            &["wag", "huwag", "don't", "dont", "without", "keep", "leave"],
            &["intro", "start", "beginning", "simula", "umpisa"],
        ],
        why: "VeeCut picks the lines that stay by itself. To keep the start, name what stays.",
        say: "keep only the first 20 seconds",
        ..NOTHING
    },
    Gap {
        words: &[&["redo", "i-redo"]],
        why: "Redo does that.",
        command: Some(("redo", "redo")),
        ..NOTHING
    },
    Gap {
        words: &[&[
            "undo",
            "i-undo",
            "bring it back",
            "take that back",
            "ibalik mo",
            "ibalik sa dati",
            "balik sa dati",
        ]],
        why: "Undo does that.",
        command: Some(("undo", "undo")),
        ..NOTHING
    },
    Gap {
        words: &[
            &["too", "also", "another", "din", "rin"],
            &["version", "versions"],
        ],
        why: "An edit has one shape. Duplicate the project first, then change the copy.",
        command: Some(("copy", "copy_project")),
        ..NOTHING
    },
    Gap {
        words: &[&["export", "render", "i-export", "download"]],
        why: "Export does that.",
        command: Some(("render --final", "render")),
        ..NOTHING
    },
];

/// Where people pick what the closest action needs a name for.
const PICKED: &[(&str, Open)] = &[
    ("add_sticker", Open::Stickers),
    ("filter", Open::Filters),
    ("effect", Open::Effects),
    ("caption_style", Open::CaptionStyles),
];

/// Actions that take something out, or change all of the video. Nobody is led to one by a guess.
const WIDE: &[&str] = &[
    "hide_text",
    "bring_back_pauses",
    "fill_frame",
    "cut_part",
    "cut_phrase",
    "cut_faster",
    "cut_to_beat",
    "make_shorter",
    "slow_motion",
    "speed_up",
    "speed_silence",
    "speed_ramp",
    "reverse",
    "mute",
    "remove",
    "remove_captions",
    "remove_music",
    "background",
    "start_over",
];

pub fn closest(text: &str, scene: &Scene, limit: usize) -> Closest {
    let mut words = corrected(lex(text), |_| false);
    // Who stands in the background is no music.
    let behind = |w: &[Lexeme]| {
        let words = w.iter().map(|w| w.word.as_str());
        words.eq(["in", "the", "background"])
    };
    if let Some(at) = words.windows(3).position(behind) {
        words.drain(at..at + 3);
    }
    let asked = meanings(&words);
    let ranked = ranked(&asked, scene.project.kind);
    let actions = ranked.iter().map(|r| r.1).take(limit).collect();
    let works = |say: &String| !understand(say, scene).is_empty();
    if let Some(mut near) = wrong(text, &words, &asked, scene) {
        near.say.retain(works);
        near.like = near.like.filter(works);
        return near;
    }
    // "Hide Maria Santos and the thing": a name VeeCut did not take for one.
    let named = |w: &Lexeme| !w.quoted && w.raw.starts_with(char::is_uppercase) && w.word != "i";
    if asked.contains("HIDE") && !text.contains('"') && words.iter().skip(1).any(named) {
        return Closest {
            why: Some(
                "To hide a name or other words on the screen, put each in quotation marks.".into(),
            ),
            say: vec!["hide \"Maria Santos\" and \"JM R\"".into()],
            actions,
            ..Default::default()
        };
    }
    let typed: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
    let typed = format!(" {} ", typed.join(" "));
    let is_there = |word: &&str| typed.contains(&format!(" {} ", word.replace('-', " ")));
    let gap = GAPS
        .iter()
        .find(|gap| gap.words.iter().all(|group| group.iter().any(is_there)));
    if let Some(gap) = gap {
        return Closest {
            why: Some(gap.why.into()),
            mistake: false,
            open: gap.open,
            command: gap.command,
            say: Some(gap.say.to_string())
                .filter(works)
                .into_iter()
                .collect(),
            like: None,
            actions: if gap.say.is_empty() {
                Vec::new()
            } else {
                actions
            },
        };
    }
    let mut near = Closest {
        actions,
        ..Default::default()
    };
    near.say = in_times(text, &asked, scene);
    near.say.retain(works);
    if near.say.is_empty()
        && let Some((best, action)) = ranked.first()
        && *best >= 0.35
        && ranked.get(1).is_none_or(|(next, _)| best - next >= 0.05)
    {
        let does = |say: &String| {
            let steps = understand(say, scene);
            steps.len() == 1 && steps[0].action == action.id
        };
        let picked = PICKED.iter().find(|(id, _)| *id == action.id);
        near.open = picked.map(|(_, open)| *open);
        if !WIDE.contains(&action.id) {
            near.say.extend(ways(action, &asked, &typed).find(does));
        }
        if near.say.is_empty() {
            near.like = example(action.id, scene).filter(does);
        }
    }
    near
}

/// What no other words can mend: a file, a time, a clip or a line that is not there, and a part
/// that only its maker can point at. With the request put right, when it is clear how.
fn wrong(text: &str, words: &[Lexeme], asked: &BTreeSet<String>, scene: &Scene) -> Option<Closest> {
    let none = Inputs::new();
    let reader = Reader::new(scene, &none);
    let because = |why: String, say: Vec<String>| {
        Some(Closest {
            why: Some(why),
            mistake: true,
            say,
            ..Default::default()
        })
    };
    if let Some((name, there)) = missing_file(words, &reader) {
        let near = there.first().filter(|file| alike(&name, file));
        let say = near.map(|file| text.replacen(&name, file, 1));
        let there = match there.as_slice() {
            [] => "Add the file first.".to_string(),
            [one] => format!("There is only {one}."),
            [first @ .., last] => format!("There are {} and {last}.", first.join(", ")),
        };
        let why = format!("There is no {name} here. {there}");
        return because(why, say.into_iter().collect());
    }
    if let Some((from, to, say)) = reader.backwards(text) {
        let why = format!("{} comes after {}.", clock(from), clock(to));
        return because(why, vec![say]);
    }
    let end = super::length(scene.project);
    let slots = reader.slots(words);
    for slot in &slots {
        let clips = scene.project.main().items.len();
        match slot {
            Slot::Nth(nth) if *nth > clips && clips > 0 => {
                let clips = crate::recipes::count(clips, "clip");
                let why = format!("There is no clip {nth}. The video has {clips}.");
                return because(why, Vec::new());
            }
            Slot::At(t) | Slot::Past(t) | Slot::Until(t) | Slot::Range(t, _) if *t > end + 0.5 => {
                let why = format!("The video is only {} long.", clock(end));
                return because(why, Vec::new());
            }
            _ => {}
        }
    }
    reader.text(text);
    if let Some(words) = reader.unsaid.take()
        && let Some(said) = reader.said()
    {
        return because(said.not_said(&words), Vec::new());
    }
    if let Some(word) = reader.nowhere(words) {
        let word = super::quote(&word, 40);
        return because(
            format!("{word} is not in the captions or titles."),
            Vec::new(),
        );
    }
    let has = |meanings: &[&str]| meanings.iter().any(|m| asked.contains(*m));
    if scene.project.track(SCENERY).is_some() && has(&["BACKGROUND"]) && has(&["HIDE"]) {
        let why = "This background is drawn, so there is nothing to blur. It can get darker.";
        return because(why.into(), vec!["make the background darker".into()]);
    }
    // "Move the text down" with both on the picture
    let placed = has(&["HIGHER", "LOWERPLACE", "OFFFACE", "MIDDLE", "MOVE"])
        || slots.iter().any(|slot| matches!(slot, Slot::Area(_)));
    let colored = has(&["FIRSTLOOK"]) || slots.iter().any(|s| matches!(s, Slot::Color(_)));
    if has(&["TEXT"])
        && (placed || colored)
        && super::captions::shown(scene.project)
        && super::text::meant(scene.project).next().is_some()
    {
        let say = ["captions", "title"].map(|what| text.replacen("text", what, 1));
        let why = "There are captions and a title. Say which.";
        return because(why.into(), say.into());
    }
    // "Move the title Day 2 up" where no title says that
    let nameless = |m: &String| m.starts_with(char::is_uppercase);
    if has(&["TITLE", "TEXT", "HOOK", "NAMETAG", "ENDCARD"])
        && has(&[
            "REMOVE",
            "HIDE",
            "MOVE",
            "HIGHER",
            "LOWERPLACE",
            "BIG",
            "SMALL",
        ])
        && !has(&["ADD"])
        && !asked.iter().all(nameless)
    {
        let texts = super::text::written(scene.project);
        let texts = texts.map(|(_, text)| super::quote(&text.text.replace(['*', '\n'], " "), 30));
        let texts: Vec<String> = texts.take(3).collect();
        let why = match texts.as_slice() {
            [] => "There is no title in this edit.".to_string(),
            [one] => format!("The one text here says {one}."),
            [first @ .., last] => {
                format!("The texts here say {} and {last}.", first.join(", "))
            }
        };
        return because(why, Vec::new());
    }
    // "Slow down the best moment"
    const VAGUE: [&str; 10] = [
        "moment", "moments", "part", "parts", "bit", "bits", "section", "scene", "parte", "eksena",
    ];
    const NAMED: [&str; 6] = ["START", "ATSTART", "MIDDLE", "END", "ATEND", "middle"];
    let verbs = [
        (["SLOW", "SLOWMO"], "slow down"),
        (["FAST", "FAST"], "speed up"),
        (["REMOVE", "TRIM"], "cut"),
    ];
    let mut verbs = verbs.iter().filter(|(meanings, _)| has(meanings));
    if let (Some((_, verb)), None) = (verbs.next(), verbs.next())
        && words.iter().any(|w| VAGUE.contains(&w.word.as_str()))
        && slots.iter().all(|slot| *slot == Slot::Piece)
        && !has(&NAMED)
    {
        return Some(Closest {
            why: Some("Say which words, or give a time.".into()),
            mistake: true,
            like: Some(format!("{verb} 2 seconds at 0:05")),
            ..Default::default()
        });
    }
    None
}

/// The file a request names that is not here, and those of its kind that are, the closest first.
fn missing_file(words: &[Lexeme], reader: &Reader) -> Option<(String, Vec<String>)> {
    let known = |name: &str| {
        let name: Vec<String> = lex(name).into_iter().map(|l| l.word).collect();
        let name = name.join(" ");
        let has = |file: &str| file == name || file.split(' ').any(|part| part == name);
        reader.files().iter().any(|(file, ..)| has(file))
    };
    let (name, kind) = words.iter().find_map(|l| {
        let kind = kind_of(std::path::Path::new(&l.raw))?;
        (!known(&l.raw)).then(|| (l.raw.clone(), kind))
    })?;
    let project = reader.scene.project;
    // Music, sounds and voices that VeeCut made have names that nobody typed.
    let made = |value: &str| {
        let made = [AssetRole::Voice, AssetRole::Sfx, AssetRole::Mask];
        let asset = project.asset(value);
        asset.is_some_and(|a| made.contains(&a.role) || crate::sfx::made_bed(&a.path).is_some())
    };
    let files = reader.files().iter();
    let mut there: Vec<String> = files
        .filter(|(file, value, of)| *of == kind && file.contains('.') && !made(value))
        .filter_map(|(_, value, _)| {
            let asset = project.asset(value).map(|asset| asset.path.as_path());
            asset.unwrap_or(std::path::Path::new(value)).file_name()
        })
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    there.sort_by_key(|file| distance(&stem(file), &stem(&name)));
    there.dedup();
    there.truncate(3);
    Some((name, there))
}

/// The name of a file in small letters, without its ending.
fn stem(file: &str) -> String {
    let stem = std::path::Path::new(file).file_stem();
    stem.unwrap_or_default().to_string_lossy().to_lowercase()
}

/// Whether one name is a slip for the other: "staton.jpg" for "station.jpg".
fn alike(typed: &str, file: &str) -> bool {
    let (typed, file) = (stem(typed), stem(file));
    distance(&typed, &file) <= (file.chars().count() / 4).clamp(1, 3)
}

/// Each place where words in a request are said, when that is more than one and nothing tells which
/// is meant: its time, and the request for there. The latest comes first, so that one after the
/// other they do it everywhere.
pub fn places(steps: &[Match], scene: &Scene) -> Vec<(f64, Vec<Match>)> {
    let none = Inputs::new();
    let reader = Reader::new(scene, &none);
    let several = |step: &Match| {
        let phrase = step.inputs.get("phrase");
        let phrase = phrase.filter(|_| !step.inputs.contains_key("which"))?;
        let said = reader.said()?;
        let found = said.find(phrase);
        let times: Vec<(f64, f64)> = found.iter().map(|range| said.time(range)).collect();
        let here = times.iter().any(|(a, b)| (*a..=*b).contains(&scene.at));
        (times.len() > 1 && !here).then_some(times)
    };
    let mut asked = steps.iter().enumerate();
    let Some((i, times)) = asked.find_map(|(i, step)| Some((i, several(step)?))) else {
        return Vec::new();
    };
    let step = &steps[i];
    let action = find(step.action).expect("listed");
    let stretches = action.inputs.iter().any(|input| input.id == "from");
    let there = |(from, to): (f64, f64)| {
        let (id, times) = match step.action {
            "cut_phrase" => {
                let words = &reader.said().expect("it is said").words.words;
                let (from, to) = cuts::with_gap(words, from, to, super::length(scene.project));
                ("cut_part", vec![("from", from), ("to", to)])
            }
            // Once it is said.
            "freeze" => ("freeze", vec![("at", to + 0.05)]),
            id if stretches => (id, vec![("from", from), ("to", to)]),
            id => (id, vec![("at", from - 0.1)]),
        };
        let mut inputs = step.inputs.clone();
        inputs.remove("phrase");
        let time = |t: f64| ((t.max(0.0) * 1000.0).round() / 1000.0).to_string();
        inputs.extend(times.into_iter().map(|(id, t)| (id.to_string(), time(t))));
        let mut steps = steps.to_vec();
        steps[i] = reader.matched(id, inputs);
        (from, steps)
    };
    times.into_iter().rev().map(there).collect()
}

/// The actions people ask for in words like these, best first, each with how much it has in common
/// with them, up to 1.
fn ranked(asked: &BTreeSet<String>, kind: VideoKind) -> Vec<(f64, &'static Action)> {
    let fits = |action: &Action| action.kinds.is_empty() || action.kinds.contains(&kind);
    let mut ranked: Vec<(f64, &'static Action)> = PATTERNS
        .iter()
        .filter(|(action, _)| fits(action))
        .map(|(action, ways)| {
            let score = ways.iter().map(|way| common(way, asked));
            (score.fold(0.0, f64::max), *action)
        })
        .filter(|(score, _)| *score > 0.2)
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranked
}

fn common(way: &BTreeSet<String>, asked: &BTreeSet<String>) -> f64 {
    // Every action adds, removes or makes something, somewhere.
    let generic = [
        "REMOVE", "TRIM", "ADD", "MAKE", "USE", "FIX", "STYLE", "ALL", "MORE", "BIT", "ONLY",
        "START", "MIDDLE", "END", "ATSTART", "ATEND", "clip",
    ];
    let generic = |w: &str| generic.contains(&w) || COLORS.iter().any(|(name, _)| *name == w);
    let weigh = |words: &mut dyn Iterator<Item = &String>| -> f64 {
        let weight = |w: &String| if generic(w) { 0.2 } else { 1.0 };
        words.map(weight).sum()
    };
    let shared = weigh(&mut way.intersection(asked));
    let common = shared / weigh(&mut way.union(asked)).max(0.1);
    // Nobody who wants a filter wants to take one off.
    if takes_off(way) == takes_off(asked) {
        common
    } else {
        common * 0.5
    }
}

fn takes_off(words: &BTreeSet<String>) -> bool {
    ["REMOVE", "TRIM"].iter().any(|verb| words.contains(*verb))
}

/// "Cut the middle" and "trim from 5 to 10" with the times or the verb that leave no doubt.
fn in_times(text: &str, asked: &BTreeSet<String>, scene: &Scene) -> Vec<String> {
    let none = Inputs::new();
    let reader = Reader::new(scene, &none);
    // "Cut the black at the start" is about the black.
    let plain = [
        "middle", "center", "gitna", "clip", "clips", "until", "till", "hanggang",
    ];
    let known = |m: &String| {
        m.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit())
            || plain.contains(&m.as_str())
    };
    if !asked.iter().all(known) {
        return Vec::new();
    }
    let end = super::length(scene.project);
    if let Some((slot, stops)) = reader.open_cut(text)
        && let Slot::At(at) | Slot::Until(at) = slot
        && (0.5..end - 0.5).contains(&at)
    {
        let when = clock(at);
        let other = match slot {
            _ if stops => format!("freeze at {when}"),
            Slot::Until(_) => format!("cut 0:00 to {when}"),
            _ => format!("make it {at:.0} seconds"),
        };
        return vec![format!("keep only 0:00 to {when}"), other];
    }
    let has = |meanings: &[&str]| meanings.iter().any(|m| asked.contains(*m));
    // "Delete the captions at the end" is not about the end of the video.
    let part = [
        "REMOVE", "TRIM", "SHORT", "START", "ATSTART", "MIDDLE", "END", "ATEND",
    ];
    let thing = |m: &String| m.starts_with(char::is_uppercase) && !part.contains(&m.as_str());
    if !has(&["REMOVE", "TRIM", "SHORT"]) || asked.iter().any(thing) {
        return Vec::new();
    }
    let part = reader.named_part(
        has(&["START", "ATSTART"]),
        has(&["MIDDLE", "middle", "center", "gitna"]),
        has(&["END", "ATEND"]),
    );
    if let Some((from, to)) = part {
        return vec![format!("cut {} to {}", clock(from), clock(to))];
    }
    // To some people trimming to a part keeps it, and to others it goes.
    let lower = text.to_lowercase();
    let verb = ["trim", "i-trim", "crop"];
    let Some(verb) = verb.into_iter().find(|verb| lower.contains(verb)) else {
        return Vec::new();
    };
    let at = lower.find(verb).unwrap_or_default();
    let rest = text.get(at + verb.len()..).unwrap_or_default();
    ["cut", "keep only"]
        .map(|verb| format!("{verb}{rest}"))
        .into()
}

/// The ways people ask for `action`, the closest to what was `typed` first.
fn ways(
    action: &'static Action,
    asked: &BTreeSet<String>,
    typed: &str,
) -> impl Iterator<Item = String> {
    let same = |way: &str| {
        let words = way
            .split(' ')
            .filter(|word| typed.contains(&format!(" {word} ")));
        words.count()
    };
    let near = |way: &str| common(&meanings(&lex(way)), asked);
    // Nobody who wants it higher is told how to lower it.
    const RIVALS: [(&str, &str); 7] = [
        ("HIGHER", "LOWERPLACE"),
        ("BIG", "SMALL"),
        ("LOUDER", "QUIETER"),
        ("FAST", "SLOW"),
        ("BRIGHT", "DARK"),
        ("WARM", "COOL"),
        ("ATSTART", "ATEND"),
    ];
    let against = |way: &BTreeSet<String>| {
        let one = |a: &str, b: &str| asked.contains(a) && way.contains(b);
        RIVALS.iter().any(|(a, b)| one(a, b) || one(b, a))
    };
    let off = |way: &&str| {
        let way = meanings(&lex(way));
        takes_off(&way) == takes_off(asked) && !against(&way)
    };
    // Times of ours would be nobody's.
    let timed = |way: &&str| way.contains(|c: char| c.is_ascii_digit());
    let ways = action
        .words
        .iter()
        .copied()
        .filter(|way| off(way) && !timed(way));
    let mut ways: Vec<&str> = ways.collect();
    ways.sort_by(|a, b| (near(b).total_cmp(&near(a))).then(same(b).cmp(&same(a))));
    ways.into_iter().map(str::to_string)
}

/// How to ask for an action that needs something.
fn example(action: &str, scene: &Scene) -> Option<String> {
    let file = || {
        let picture = |kind: &AssetKind| matches!(kind, AssetKind::Image);
        let asset = scene
            .project
            .assets
            .iter()
            .find(|asset| picture(&asset.kind))?;
        Some(asset.path.file_name()?.to_string_lossy().into_owned())
    };
    Some(match action {
        "cut_phrase" => "cut the part where I say \"you know\"".into(),
        "fix_word" => "change \"old word\" to \"new word\"".into(),
        "say_instead" => "have the voice say \"new words\" instead of \"old words\"".into(),
        "add_sticker" => "add a fire sticker".into(),
        "name_tag" => "add a name tag \"Maria Santos\"".into(),
        "voice_over" => "add a voice-over \"Hello and welcome\"".into(),
        "picture_here" => format!("show {} at 0:05", file()?),
        "corner_picture" => format!("put {} in the corner", file()?),
        "side_by_side" => format!("split screen with {}", file()?),
        _ => return None,
    })
}
