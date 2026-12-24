//! What VeeCut says to words it did not understand: the closest it has, in words that work in this
//! edit, and why it leaves a thing alone that no action does.

use std::collections::BTreeSet;

use super::understand::{PATTERNS, Reader, Slot, corrected, lex, meanings, understand};
use super::words::COLORS;
use super::{Action, Inputs, Scene, clock};
use crate::project::{AssetKind, VideoKind};

/// What comes closest to words VeeCut did not understand.
#[derive(Clone, Debug, Default)]
pub struct Closest {
    /// Why it does not do that, when it knows.
    pub why: Option<&'static str>,
    /// What does it outside of the actions: the command, and the MCP tool.
    pub command: Option<(&'static str, &'static str)>,
    /// What to say instead, best first, when that is clear. All of it works in this edit.
    pub say: Vec<String>,
    /// How to ask for the closest action, with a name or a time of ours in place of theirs.
    pub like: Option<String>,
    /// The closest actions, best first. Empty when nothing is close.
    pub actions: Vec<&'static Action>,
}

struct Gap {
    /// One word or phrase of each group is there when somebody asks for it.
    words: &'static [&'static [&'static str]],
    /// Also shown in the app, so it names no command.
    why: &'static str,
    /// The closest thing that works, word for word. May be empty.
    say: &'static str,
}

/// What people ask the actions for and something else does.
const COMMANDS: &[(&str, (&str, &str))] = &[
    (UNDO, ("undo", "undo")),
    (COPY, ("copy", "copy_project")),
    (EXPORT, ("render --final", "render")),
];
const UNDO: &str = "Undo does that.";
const COPY: &str = "An edit has one shape. Duplicate the project first, then change the copy.";
const EXPORT: &str = "Export does that.";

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

/// What people ask for that no action does.
const GAPS: &[Gap] = &[
    Gap {
        words: &[&["fade", "fades", "fade-in", "fade-out"], MUSIC],
        why: "Music fades out at the end by itself.",
        say: "",
    },
    Gap {
        words: &[
            &["blur", "i-blur", "censor", "pixelate"],
            &["face", "faces", "mukha", "plate", "plates"],
        ],
        why: "A blur stays in one place here, so it can't follow a face.",
        say: "",
    },
    Gap {
        words: &[&["progress bar", "progressbar", "loading bar"]],
        why: "A progress bar is in the app under Text: add a Meter there.",
        say: "",
    },
    Gap {
        words: &[
            &["fade", "fades", "fade-in", "fade-out"],
            &[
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
        why: "Music fades out at the end by itself. The picture has no fade there.",
        say: "add an end card",
    },
    Gap {
        words: &[&[
            "translate",
            "translation",
            "translated",
            "isalin",
            "i-translate",
        ]],
        why: "VeeCut does not translate.",
        say: "",
    },
    Gap {
        words: &[&["outline", "outlines", "border", "stroke"], CAPTIONS],
        why: "The outline comes with the caption style.",
        say: "bold pop captions",
    },
    Gap {
        words: &[&["font", "fonts", "typeface"]],
        why: "The font comes with the caption style.",
        say: "handwritten captions",
    },
    Gap {
        words: &[TAKE_OUT, &["watermark", "logo", "object", "person", "tao"]],
        why: "VeeCut can blur a spot, but not take a thing out of the picture.",
        say: "blur the top right corner",
    },
    Gap {
        words: &[
            &[
                "dramatic",
                "epic",
                "sad",
                "scary",
                "romantic",
                "suspense",
                "spooky",
                "malungkot",
                "nakakatakot",
            ],
            MUSIC,
        ],
        why: "Music by VeeCut is calm, gentle or upbeat. A song of yours goes in by its file name.",
        say: "add calm music",
    },
    Gap {
        words: &[&["zoom", "i-zoom"], &["face", "mukha"]],
        why: "A zoom needs a moment, such as “zoom in at 0:05”. A crop stays close all the time.",
        say: "crop to my face",
    },
    Gap {
        words: &[&["rotate", "i-rotate", "turn sideways"]],
        why: "VeeCut turns a video over, but not by a quarter.",
        say: "flip the video upside down",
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
        say: "",
    },
    Gap {
        words: &[&["undo", "i-undo", "bring it back", "ibalik mo"]],
        why: UNDO,
        say: "",
    },
    Gap {
        words: &[
            &["too", "also", "another", "din", "rin"],
            &["version", "versions"],
        ],
        why: COPY,
        say: "",
    },
    Gap {
        words: &[&["export", "render", "i-export", "download"]],
        why: EXPORT,
        say: "",
    },
];

pub fn closest(text: &str, scene: &Scene, limit: usize) -> Closest {
    let words = corrected(lex(text), |_| false);
    let asked = meanings(&words);
    let ranked = ranked(&asked, scene.project.kind);
    let actions = ranked.iter().map(|r| r.1).take(limit).collect();
    let works = |say: &String| !understand(say, scene).is_empty();
    let typed: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
    let typed = format!(" {} ", typed.join(" "));
    let is_there = |word: &&str| typed.contains(&format!(" {} ", word.replace('-', " ")));
    let gap = GAPS
        .iter()
        .find(|gap| gap.words.iter().all(|group| group.iter().any(is_there)));
    if let Some(gap) = gap {
        let command = COMMANDS.iter().find(|(why, _)| *why == gap.why);
        return Closest {
            why: Some(gap.why),
            command: command.map(|(_, command)| *command),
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
        near.say.extend(ways(action, &asked, &typed).find(does));
        if near.say.is_empty() {
            near.like = example(action.id, scene).filter(does);
        }
    }
    near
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
    if let Some((slot, stops)) = reader.open_cut(text)
        && let Slot::At(at) | Slot::Until(at) = slot
        && (0.5..crate::actions::length(scene.project) - 0.5).contains(&at)
    {
        let when = clock(at);
        let other = match slot {
            _ if stops => format!("freeze at {when}"),
            Slot::Until(_) => format!("cut 0:00 to {when}"),
            // "Putulin mo sa 20 seconds" is also how long it gets.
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
    let off = |way: &&str| takes_off(&meanings(&lex(way))) == takes_off(asked);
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
        "add_sticker" => "add a fire sticker".into(),
        "name_tag" => "add a name tag \"Maria Santos\"".into(),
        "voice_over" => "add a voice-over \"Hello and welcome\"".into(),
        "picture_here" => format!("show {} at 0:05", file()?),
        "corner_picture" => format!("put {} in the corner", file()?),
        "side_by_side" => format!("split screen with {}", file()?),
        _ => return None,
    })
}
