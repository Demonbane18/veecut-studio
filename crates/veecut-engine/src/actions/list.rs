//! The list itself, and the two actions about the edit as a whole: starting over and checking it.
//!
//! An action is listed only when [`super::run`] can do it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::said::Said;
use super::{
    Action, Edit, FileKind, Group, Input, InputKind, Report, Scene, clock, nothing, quote,
};
use crate::graphics::{self, FaceFit};
use crate::project::{
    Asset, AssetRole, Canvas, ItemBody, PROJECT_FILE, Project, TrackKind, VideoKind,
};
use crate::recipes::{self, EditRequest, SUMMARY_PREFIX, count};
use crate::render::{self, Quality, RenderOptions};
use crate::transcript::Transcript;
use crate::workspace::relink;
use crate::{footage, qa, speak, transcribe, voices};

use VideoKind::{
    Clips, Documentary, Explainer, Podcast, Promo, TalkingHeadLong, TalkingHeadShort, Tutorial,
    Vlog,
};

const DAY: f64 = 24.0 * 60.0 * 60.0;

/// A moment on the timeline, worked out when left out.
const fn moment(id: &'static str, label: &'static str) -> Input {
    Input {
        id,
        label,
        kind: InputKind::Seconds {
            min: 0.0,
            max: DAY,
            default: None,
        },
        required: false,
    }
}

const fn lasts(default: Option<f64>) -> Input {
    Input {
        id: "seconds",
        label: "Seconds",
        kind: InputKind::Seconds {
            min: 0.5,
            max: 600.0,
            default,
        },
        required: false,
    }
}

const fn text(id: &'static str, label: &'static str, required: bool) -> Input {
    Input {
        id,
        label,
        kind: InputKind::Text { default: None },
        required,
    }
}

const fn choice(
    id: &'static str,
    label: &'static str,
    options: &'static [(&'static str, &'static str)],
    default: &'static str,
) -> Input {
    Input {
        id,
        label,
        kind: InputKind::Choice { options, default },
        required: false,
    }
}

const fn number(id: &'static str, label: &'static str, min: f64, max: f64, default: f64) -> Input {
    Input {
        id,
        label,
        kind: InputKind::Number { min, max, default },
        required: false,
    }
}

const fn file(what: FileKind, required: bool) -> Input {
    Input {
        id: "file",
        label: "File",
        kind: InputKind::File { what },
        required,
    }
}

const STRENGTH: Input = choice(
    "strength",
    "Strength",
    &[("soft", "Soft"), ("medium", "Medium"), ("strong", "Strong")],
    "medium",
);

/// Which clips. Left out: the selected one, or the whole video when nothing is selected.
const CLIPS: Input = choice(
    "clips",
    "Where",
    &[("all", "Whole video"), ("this", "This clip")],
    "all",
);

/// Which of several things of a kind.
const WHICH: Input = choice(
    "which",
    "Which",
    &[
        ("only", "The only one"),
        ("first", "First"),
        ("last", "Last"),
        ("all", "All"),
    ],
    "only",
);

/// The name of a sticker, or the words a text shows: which of several is meant.
const NAME: Input = text("name", "Name", false);

/// Which words on screen.
const WORDS_OF: Input = choice(
    "of",
    "What",
    &[("captions", "Captions"), ("titles", "Titles")],
    "captions",
);

const COLOR: Input = Input {
    id: "color",
    label: "Color",
    kind: InputKind::Color { default: None },
    required: false,
};

pub(super) static ACTIONS: &[Action] = &[
    Action {
        id: "cut_pauses",
        name: "Cut pauses",
        about: "Removes the silences between words",
        icon: "scissors",
        group: Group::Cut,
        words: &[
            "cut the pauses",
            "tighten the video",
            "pauses",
            "tanggalin ang patay na oras",
        ],
        inputs: &[choice(
            "pace",
            "Pace",
            &[
                ("natural", "Natural"),
                ("tight", "Tight"),
                ("calm", "Only long ones"),
            ],
            "natural",
        )],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Tutorial,
            Podcast,
            Clips,
            Explainer,
            Documentary,
        ],
    },
    Action {
        id: "bring_back_pauses",
        name: "Bring back pauses",
        about: "Joins short silences back into the recording without bringing back words",
        icon: "arrow-counter-clockwise",
        group: Group::Cut,
        words: &["cut less", "bring back the pauses", "ibalik yung mga pause"],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "cut_retakes",
        name: "Cut retakes",
        about: "Removes lines said twice, false starts and ums",
        icon: "repeat",
        group: Group::Cut,
        words: &[
            "cut the retakes",
            "remove the ums",
            "remove ums and repeats",
            "remove filler words and mistakes",
            "tanggalin ang paulit-ulit",
        ],
        inputs: &[choice(
            "which",
            "Which",
            &[("sure", "Clear ones"), ("all", "All")],
            "sure",
        )],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Tutorial,
            Podcast,
            Clips,
            Explainer,
            Documentary,
        ],
    },
    Action {
        id: "cut_phrase",
        name: "Cut phrase",
        about: "Removes words by what is said",
        icon: "text-strikethrough",
        group: Group::Cut,
        words: &["cut the part where I say", "tanggalin yung sinabi kong"],
        inputs: &[text("phrase", "Words", true), WHICH],
        kinds: &[],
    },
    Action {
        id: "cut_part",
        name: "Cut a part",
        about: "Takes a part out and closes the gap",
        icon: "scissors",
        group: Group::Cut,
        words: &[
            "cut the first 3 seconds",
            "cut from 0:05 to 0:10",
            "delete the last clip",
            "tanggalin ang unang 3 seconds",
        ],
        inputs: &[moment("from", "From"), moment("to", "To")],
        kinds: &[],
    },
    Action {
        id: "make_shorter",
        name: "Make shorter",
        about: "Keeps the strongest lines up to a length",
        icon: "arrows-in-line-horizontal",
        group: Group::Cut,
        words: &[
            "make it shorter",
            "shorten the video",
            "paikliin mo",
            "a shorter version",
            "make a shorter cut",
        ],
        inputs: &[Input {
            id: "length",
            label: "Length",
            kind: InputKind::Seconds {
                min: 5.0,
                max: 3600.0,
                default: None,
            },
            required: false,
        }],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Podcast,
            Clips,
            Documentary,
            Vlog,
        ],
    },
    Action {
        id: "cut_to_beat",
        name: "Cut to the beat",
        about: "Moves the cuts onto the beat of the music",
        icon: "magnet",
        group: Group::Cut,
        words: &[
            "cut to the beat",
            "sync the cuts to the music",
            "isabay ang cuts sa beat",
        ],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "cut_faster",
        name: "Faster cuts",
        about: "Cuts twice as often, on the beat",
        icon: "lightning",
        group: Group::Cut,
        words: &["make the cuts faster", "faster cuts", "bilisan ang cuts"],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "beat_marks",
        name: "Beat marks",
        about: "Shows the beats on the timeline",
        icon: "map-pin",
        group: Group::Cut,
        words: &[
            "mark the beats",
            "show the beats on the timeline",
            "lagyan ng beat markers",
        ],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "add_captions",
        name: "Add captions",
        about: "Writes what is said on the picture",
        icon: "closed-captioning",
        group: Group::Captions,
        words: &[
            "add captions",
            "captions",
            "lagyan ng captions",
            "captions on",
        ],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "caption_style",
        name: "Caption style",
        about: "Changes how the captions look",
        icon: "text-aa",
        group: Group::Captions,
        words: &[
            "big yellow captions",
            "clean captions",
            "karaoke captions",
            "bold pop captions",
            "minimal captions",
            "subtitle style captions",
            "handwritten captions",
            "gaming captions",
            "make the captions yellow",
        ],
        inputs: &[
            choice(
                "style",
                "Style",
                &[
                    ("white_yellow", "White and yellow"),
                    ("big_yellow", "Big yellow"),
                    ("clean", "Clean"),
                    ("karaoke", "Karaoke"),
                    ("bold_pop", "Bold pop"),
                    ("subtitle", "Subtitle"),
                    ("minimal", "Minimal"),
                    ("hype", "Hype"),
                    ("candy", "Candy"),
                    ("handwritten", "Handwritten"),
                    ("elegant", "Elegant"),
                    ("storytime", "Storytime"),
                    ("arcade", "Arcade"),
                ],
                "big_yellow",
            ),
            COLOR,
            Input {
                id: "highlight",
                label: "Spoken word",
                kind: InputKind::Color { default: None },
                required: false,
            },
            WORDS_OF,
        ],
        kinds: &[],
    },
    Action {
        id: "caption_size",
        name: "Caption size",
        about: "Makes the captions bigger or smaller",
        icon: "text-t",
        group: Group::Captions,
        words: &[
            "bigger captions",
            "make the captions bigger",
            "add big captions",
            "lakihan ang captions",
        ],
        inputs: &[
            choice(
                "size",
                "Size",
                &[("bigger", "Bigger"), ("smaller", "Smaller")],
                "bigger",
            ),
            // A part of the height of the picture.
            number("height", "Exact size", 0.02, 0.2, 0.045),
            WORDS_OF,
        ],
        kinds: &[],
    },
    Action {
        id: "fix_word",
        name: "Fix a word",
        about: "Corrects a misheard word everywhere",
        icon: "pencil-simple",
        group: Group::Captions,
        words: &["fix the word", "correct the spelling", "itama ang salita"],
        inputs: &[
            text("wrong", "Wrong word", true),
            text("right", "Right word", true),
        ],
        kinds: &[],
    },
    Action {
        id: "remove_captions",
        name: "Remove captions",
        about: "Takes the captions off",
        icon: "x-square",
        group: Group::Captions,
        words: &[
            "remove the captions",
            "hide the captions",
            "tanggalin ang captions",
            "captions are doubled",
        ],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "add_hook",
        name: "Add hook",
        about: "Opens with big text that makes people stay",
        icon: "lightning",
        group: Group::Text,
        words: &["add a hook", "hook", "lagyan ng hook"],
        inputs: &[text("text", "Text", false)],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Clips,
            Explainer,
            Documentary,
            Podcast,
        ],
    },
    Action {
        id: "add_title",
        name: "Add title",
        about: "Pops in text, clear of the face",
        icon: "text-h",
        group: Group::Text,
        words: &["add a title", "title", "lagyan ng title"],
        inputs: &[
            text("text", "Text", false),
            moment("at", "From"),
            lasts(Some(3.0)),
            choice(
                "place",
                "Place",
                &[("top", "Top"), ("middle", "Middle"), ("bottom", "Bottom")],
                "top",
            ),
        ],
        kinds: &[],
    },
    Action {
        id: "change_text",
        name: "Change text",
        about: "Gives a title or a caption other words",
        icon: "pencil-simple",
        group: Group::Text,
        words: &["change the title to", "palitan ang title ng"],
        inputs: &[
            text("text", "New words", true),
            choice(
                "what",
                "What",
                &[
                    ("text", "Any text"),
                    ("title", "Title"),
                    ("hook", "Hook"),
                    ("name_tag", "Name tag"),
                    ("end_card", "End card"),
                    ("captions", "Caption"),
                ],
                "text",
            ),
            NAME,
            WHICH,
            moment("at", "At"),
        ],
        kinds: &[],
    },
    Action {
        id: "add_sticker",
        name: "Add sticker",
        about: "Puts a sticker on the video, clear of the face",
        icon: "sticker",
        group: Group::Text,
        words: &["add a sticker", "sticker", "lagyan ng sticker"],
        inputs: &[
            text("sticker", "Sticker", true),
            moment("at", "From"),
            lasts(Some(3.0)),
        ],
        kinds: &[],
    },
    Action {
        id: "name_tag",
        name: "Name tag",
        about: "Shows who is talking",
        icon: "identification-badge",
        group: Group::Text,
        words: &["add a name tag", "name tag", "lagyan ng pangalan"],
        inputs: &[
            text("name", "Name", true),
            text("role", "Role", false),
            moment("at", "From"),
        ],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Podcast,
            Documentary,
            Clips,
        ],
    },
    Action {
        id: "end_card",
        name: "End card",
        about: "Asks people to follow at the end",
        icon: "flag-checkered",
        group: Group::Text,
        words: &["add an end card", "end card", "lagyan ng outro"],
        inputs: &[
            Input {
                id: "text",
                label: "Text",
                kind: InputKind::Text {
                    default: Some("Follow for more"),
                },
                required: false,
            },
            lasts(Some(3.0)),
        ],
        kinds: &[],
    },
    Action {
        id: "add_music",
        name: "Add music",
        about: "Plays under the video, quieter while you talk",
        icon: "music-notes",
        group: Group::Sound,
        words: &["add music", "music", "lagyan ng music", "use this song"],
        inputs: &[
            file(FileKind::Audio, false),
            choice(
                "bed",
                "Music by VeeCut",
                &[
                    ("auto", "Best one"),
                    ("pads", "Calm"),
                    ("plucks", "Gentle"),
                    ("beat", "Upbeat"),
                    ("arcade", "Arcade"),
                    ("forest", "Night forest"),
                ],
                "auto",
            ),
        ],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Tutorial,
            Podcast,
            Clips,
            Explainer,
            Documentary,
            Vlog,
            Promo,
        ],
    },
    Action {
        id: "remove_music",
        name: "Remove music",
        about: "Takes the music out",
        icon: "speaker-slash",
        group: Group::Sound,
        words: &["remove the music", "tanggalin ang music"],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "add_sounds",
        name: "Add sounds",
        about: "A small sound when text or a picture lands",
        icon: "speaker-high",
        group: Group::Sound,
        words: &[
            "add sound effects",
            "sound effects",
            "lagyan ng sound effects",
        ],
        inputs: &[choice(
            "level",
            "Level",
            &[("soft", "Soft"), ("loud", "Loud")],
            "soft",
        )],
        kinds: &[],
    },
    Action {
        id: "voice_over",
        name: "Voice-over",
        about: "Reads your words out loud, with captions",
        icon: "microphone-stage",
        group: Group::Sound,
        words: &["add a voice-over", "read out loud", "lagyan ng boses"],
        inputs: &[
            text("text", "Words", true),
            text("voice", "Voice", false),
            moment("at", "From"),
            choice(
                "captions",
                "Captions",
                &[("on", "On"), ("off", "Off")],
                "on",
            ),
            choice(
                "download",
                "Get the voice",
                &[("ask", "Ask first"), ("yes", "Yes")],
                "ask",
            ),
        ],
        kinds: &[],
    },
    Action {
        id: "change_voice",
        name: "Another voice",
        about: "Reads the script again, about as long as it takes to listen to it",
        icon: "chat-circle-dots",
        group: Group::Sound,
        words: &[
            "change the voice",
            "use a different voice",
            "palitan mo yung boses",
        ],
        inputs: &[
            text("voice", "Voice", false),
            choice(
                "download",
                "Get the voice",
                &[("ask", "Ask first"), ("yes", "Yes")],
                "ask",
            ),
        ],
        kinds: &[VideoKind::Explainer],
    },
    Action {
        id: "say_instead",
        name: "Say it differently",
        about: "Changes words in the script and reads it again",
        icon: "chat-circle-text",
        group: Group::Sound,
        words: &["change what the voice says", "palitan ang sabi ng boses"],
        inputs: &[
            text("wrong", "Instead of", true),
            text("right", "Say", true),
            choice(
                "download",
                "Get the voice",
                &[("ask", "Ask first"), ("yes", "Yes")],
                "ask",
            ),
        ],
        kinds: &[],
    },
    Action {
        id: "clean_voice",
        name: "Clean voice",
        about: "Takes the noise away and evens out the voice",
        icon: "microphone",
        group: Group::Sound,
        words: &[
            "clean up my voice",
            "remove the noise",
            "remove the background noise",
            "tanggalin ang ingay",
        ],
        inputs: &[
            choice(
                "strength",
                "Strength",
                &[
                    ("soft", "Soft"),
                    ("medium", "Medium"),
                    ("strong", "Strong"),
                    ("off", "Off"),
                ],
                "medium",
            ),
            CLIPS,
        ],
        kinds: &[],
    },
    Action {
        id: "voice_effect",
        name: "Voice effect",
        about: "Robot, deep, phone call and more",
        icon: "robot",
        group: Group::Sound,
        words: &[
            "make me sound like a robot",
            "make my voice deeper",
            "chipmunk voice",
            "phone call voice",
            "gawing robot ang boses ko",
        ],
        inputs: &[
            choice(
                "effect",
                "Effect",
                &[
                    ("deep", "Deep"),
                    ("high", "High"),
                    ("robot", "Robot"),
                    ("phone", "Phone"),
                    ("megaphone", "Megaphone"),
                    ("radio", "Radio"),
                    ("echo", "Echo"),
                    ("cave", "Cave"),
                    ("underwater", "Underwater"),
                    ("none", "None"),
                ],
                "robot",
            ),
            moment("from", "From"),
            moment("to", "To"),
            text("phrase", "While saying", false),
        ],
        kinds: &[],
    },
    Action {
        id: "volume",
        name: "Volume",
        about: "Makes the music, voice or sounds louder or quieter",
        icon: "speaker-low",
        group: Group::Sound,
        words: &[
            "lower the music",
            "make my voice louder",
            "make the music louder",
            "make it louder",
            "hinaan ang music",
            "lakasan ang boses ko",
        ],
        inputs: &[
            choice(
                "of",
                "What",
                &[
                    ("everything", "Everything"),
                    ("music", "Music"),
                    ("voice", "Voice"),
                    ("sounds", "Sounds"),
                ],
                "everything",
            ),
            choice(
                "change",
                "Change",
                &[("louder", "Louder"), ("quieter", "Quieter")],
                "louder",
            ),
            STRENGTH,
        ],
        kinds: &[],
    },
    Action {
        id: "mute",
        name: "Mute",
        about: "Turns the sound off, or on again",
        icon: "speaker-slash",
        group: Group::Sound,
        words: &[
            "mute the video",
            "mute the music",
            "unmute the video",
            "i-mute ang video",
        ],
        inputs: &[
            choice(
                "of",
                "What",
                &[
                    ("video", "The video"),
                    ("voice", "Voice"),
                    ("music", "Music"),
                    ("sounds", "Sounds"),
                    ("everything", "Everything"),
                ],
                "video",
            ),
            choice("sound", "Sound", &[("off", "Off"), ("on", "On")], "off"),
            moment("from", "From"),
            moment("to", "To"),
        ],
        kinds: &[],
    },
    Action {
        id: "clip_sound",
        name: "Separate sound",
        about: "Puts the sound of the video on its own track",
        icon: "waveform",
        group: Group::Sound,
        words: &[
            "separate the audio",
            "detach the audio",
            "ihiwalay ang audio",
        ],
        inputs: &[CLIPS],
        kinds: &[],
    },
    Action {
        id: "save_sound",
        name: "Save the sound",
        about: "Saves the sound alone as a file",
        icon: "file-audio",
        group: Group::Sound,
        words: &[
            "save the audio only",
            "save the sound as mp3",
            "i-save ang audio lang",
        ],
        inputs: &[choice(
            "format",
            "File",
            &[("mp3", "MP3"), ("m4a", "M4A"), ("wav", "WAV")],
            "mp3",
        )],
        kinds: &[],
    },
    Action {
        id: "picture_here",
        name: "Picture here",
        about: "Puts a picture beside the speaker",
        icon: "image",
        group: Group::Picture,
        words: &["put this picture", "add picture", "ilagay ang picture"],
        inputs: &[
            file(FileKind::Any, true),
            text("phrase", "While saying", false),
            moment("at", "From"),
            lasts(None),
            choice(
                "side",
                "Side",
                &[
                    ("clear", "Clear side"),
                    ("left", "Left"),
                    ("right", "Right"),
                    ("top", "Top"),
                    ("bottom", "Bottom"),
                    ("full", "Full screen"),
                ],
                "clear",
            ),
        ],
        kinds: &[],
    },
    Action {
        id: "add_broll",
        name: "Add B-roll",
        about: "Covers lines with your own footage",
        icon: "film-strip",
        group: Group::Picture,
        words: &["add b-roll", "b-roll", "use my b-roll", "lagyan ng b-roll"],
        inputs: &[file(FileKind::Any, false)],
        kinds: &[],
    },
    Action {
        id: "find_pictures",
        name: "Find pictures",
        about: "Asks free picture sites for what you name",
        icon: "globe",
        group: Group::Picture,
        words: &["find pictures", "find free pictures", "hanapan ng pictures"],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "hide_this",
        name: "Hide this",
        about: "Blurs a spot people should not see",
        icon: "eye-slash",
        group: Group::Picture,
        words: &["blur this", "takpan ito"],
        inputs: &[
            choice(
                "area",
                "Area",
                &[
                    ("center", "Center"),
                    ("top_left", "Top left"),
                    ("top", "Top"),
                    ("top_right", "Top right"),
                    ("left", "Left"),
                    ("right", "Right"),
                    ("bottom_left", "Bottom left"),
                    ("bottom", "Bottom"),
                    ("bottom_right", "Bottom right"),
                ],
                "center",
            ),
            number("x", "Left edge", 0.0, 1.0, 0.0),
            number("y", "Top edge", 0.0, 1.0, 0.0),
            number("w", "Width", 0.0, 1.0, 1.0),
            number("h", "Height", 0.0, 1.0, 1.0),
            moment("from", "From"),
            moment("to", "To"),
        ],
        kinds: &[],
    },
    Action {
        id: "hide_text",
        name: "Hide text",
        about: "Covers names, links or words on a screen recording wherever they show",
        icon: "eye-slash",
        group: Group::Picture,
        words: &[
            "blur the names",
            "hide the links",
            "takpan ang mga pangalan",
        ],
        inputs: &[
            choice(
                "what",
                "What",
                &[
                    ("names", "Names"),
                    ("links", "Links"),
                    ("handles", "@names"),
                    ("emails", "Email addresses"),
                    ("numbers", "Phone numbers"),
                    ("text", "These words"),
                    ("nothing", "Nothing"),
                ],
                "names",
            ),
            Input {
                id: "text",
                label: "Words on the screen",
                kind: InputKind::Text { default: None },
                required: false,
            },
        ],
        kinds: &[],
    },
    Action {
        id: "blur_background",
        name: "Blur background",
        about: "Softens what is behind you",
        icon: "aperture",
        group: Group::Picture,
        words: &[
            "blur the background",
            "make the background blurry",
            "i-blur ang background",
            "add background blur",
        ],
        inputs: &[
            choice(
                "strength",
                "Strength",
                &[
                    ("soft", "Soft"),
                    ("medium", "Medium"),
                    ("strong", "Strong"),
                    ("off", "Off"),
                ],
                "medium",
            ),
            moment("from", "From"),
            moment("to", "To"),
        ],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Podcast,
            Clips,
            Documentary,
            Vlog,
        ],
    },
    Action {
        id: "background",
        name: "Background",
        about: "Another color behind the words, or one that stands still",
        icon: "paint-bucket",
        group: Group::Picture,
        words: &[
            "make the background blue",
            "change the background color to black",
            "stop the background from moving",
            "remove the circles in the background",
            "gawing blue ang background",
        ],
        inputs: &[
            Input {
                id: "color",
                label: "Color",
                kind: InputKind::Color { default: None },
                required: false,
            },
            choice(
                "circles",
                "Circles",
                &[
                    ("keep", "As they are"),
                    ("still", "Still"),
                    ("none", "None"),
                ],
                "keep",
            ),
        ],
        kinds: &[Explainer],
    },
    Action {
        id: "remove_background",
        name: "Remove background",
        about: "Puts a picture or a color behind you instead",
        icon: "user-focus",
        group: Group::Picture,
        words: &[
            "remove the background",
            "remove my background",
            "tanggalin ang background",
        ],
        inputs: &[
            file(FileKind::Picture, false),
            Input {
                id: "color",
                label: "Color",
                kind: InputKind::Color { default: None },
                required: false,
            },
            moment("from", "From"),
            moment("to", "To"),
        ],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Podcast,
            Clips,
            Documentary,
            Vlog,
        ],
    },
    Action {
        id: "cinematic",
        name: "Cinematic look",
        about: "Film colors and black bars",
        icon: "film-slate",
        group: Group::Picture,
        words: &["make it cinematic", "cinematic", "add a cinematic look"],
        inputs: &[
            STRENGTH,
            choice("bars", "Bars", &[("on", "On"), ("off", "Off")], "on"),
        ],
        kinds: &[],
    },
    Action {
        id: "apply_style",
        name: "Apply style",
        about: "Restyles the whole video with a look you have",
        icon: "paint-brush",
        group: Group::Picture,
        words: &["use the style"],
        inputs: &[text("style", "Style", true)],
        kinds: &[],
    },
    Action {
        id: "filter",
        name: "Filter",
        about: "A ready-made color look",
        icon: "palette",
        group: Group::Picture,
        words: &[
            "make it black and white",
            "add a vintage filter",
            "add a film filter",
            "golden hour filter",
            "remove the filter",
            "gawing black and white",
        ],
        inputs: &[
            choice(
                "look",
                "Look",
                &[
                    ("clean", "Clean"),
                    ("bright", "Bright"),
                    ("golden", "Golden"),
                    ("sunset", "Sunset"),
                    ("rosy", "Rosy"),
                    ("peach", "Peach"),
                    ("mint", "Mint"),
                    ("ocean", "Ocean"),
                    ("arctic", "Arctic"),
                    ("forest", "Forest"),
                    ("film", "Film"),
                    ("faded", "Faded"),
                    ("vintage", "Vintage"),
                    ("nineties", "Nineties"),
                    ("noir", "Noir"),
                    ("silver", "Silver"),
                    ("drama", "Drama"),
                    ("cinema", "Cinema"),
                    ("night", "Night"),
                    ("pastel", "Pastel"),
                    ("none", "None"),
                ],
                "film",
            ),
            STRENGTH,
            CLIPS,
        ],
        kinds: &[],
    },
    Action {
        id: "colors",
        name: "Colors",
        about: "Brighter, warmer, sharper and more",
        icon: "sun",
        group: Group::Picture,
        words: &[
            "make it brighter",
            "make it warmer",
            "make the colors pop",
            "add contrast",
            "sharpen the video",
            "liwanagan ang video",
        ],
        inputs: &[
            choice(
                "change",
                "Change",
                &[
                    ("brighter", "Brighter"),
                    ("darker", "Darker"),
                    ("warmer", "Warmer"),
                    ("cooler", "Cooler"),
                    ("more_color", "More color"),
                    ("less_color", "Less color"),
                    ("more_contrast", "More contrast"),
                    ("less_contrast", "Less contrast"),
                    ("sharper", "Sharper"),
                ],
                "brighter",
            ),
            STRENGTH,
            CLIPS,
        ],
        kinds: &[],
    },
    Action {
        id: "smooth_skin",
        name: "Smooth skin",
        about: "Fewer blotches and pimples, still your face",
        icon: "user",
        group: Group::Picture,
        words: &[
            "smooth my skin",
            "make my skin smooth",
            "retouch my face",
            "remove my pimples",
            "remove the skin smoothing",
            "pakinisin ang balat ko",
        ],
        inputs: &[
            choice(
                "strength",
                "Strength",
                &[
                    ("light", "Light"),
                    ("medium", "Medium"),
                    ("strong", "Strong"),
                    ("off", "Off"),
                ],
                "medium",
            ),
            CLIPS,
        ],
        kinds: &[
            TalkingHeadShort,
            TalkingHeadLong,
            Podcast,
            Clips,
            Documentary,
            Vlog,
        ],
    },
    Action {
        id: "effect",
        name: "Effect",
        about: "VHS, shake, glow and more",
        icon: "magic-wand",
        group: Group::Picture,
        words: &[
            "add a VHS effect",
            "add film grain",
            "add a glitch effect",
            "make it glow",
            "remove the effects",
            "lagyan ng VHS effect",
        ],
        inputs: &[
            choice(
                "effect",
                "Effect",
                &[
                    ("vhs", "VHS"),
                    ("shake", "Shake"),
                    ("glitch", "Glitch"),
                    ("grain", "Film grain"),
                    ("glow", "Glow"),
                    ("light_leak", "Light leak"),
                    ("flicker", "Flicker"),
                    ("pulse", "Pulse"),
                    ("zoom_blur", "Zoom blur"),
                    ("fisheye", "Fisheye"),
                    ("mirror", "Mirror"),
                    ("mosaic", "Mosaic"),
                    ("blur", "Blur"),
                    ("neon", "Neon"),
                    ("vignette", "Dark corners"),
                    ("dust", "Dust"),
                    ("scanlines", "Scanlines"),
                    ("sketch", "Sketch"),
                    ("halftone", "Comic dots"),
                    ("posterize", "Posterize"),
                    ("duotone", "Two colors"),
                    ("none", "None"),
                ],
                "vhs",
            ),
            STRENGTH,
            moment("from", "From"),
            moment("to", "To"),
            text("phrase", "While saying", false),
        ],
        kinds: &[],
    },
    Action {
        id: "mirror",
        name: "Mirror",
        about: "Flips the picture",
        icon: "flip-horizontal",
        group: Group::Picture,
        words: &["mirror the video", "flip the video", "i-mirror ang video"],
        inputs: &[
            choice(
                "way",
                "Way",
                &[
                    ("sideways", "Left and right"),
                    ("upside_down", "Upside down"),
                ],
                "sideways",
            ),
            CLIPS,
        ],
        kinds: &[],
    },
    Action {
        id: "crop_to",
        name: "Crop",
        about: "Shows only a part of the picture",
        icon: "crop",
        group: Group::Picture,
        words: &[
            "crop to my face",
            "crop closer",
            "remove the crop",
            "i-crop sa mukha ko",
        ],
        inputs: &[
            choice(
                "part",
                "Part",
                &[
                    ("face", "The face"),
                    ("closer", "Closer"),
                    ("left", "Left half"),
                    ("right", "Right half"),
                    ("top", "Top half"),
                    ("bottom", "Bottom half"),
                    ("whole", "Everything"),
                ],
                "face",
            ),
            CLIPS,
        ],
        kinds: &[],
    },
    Action {
        id: "corner_picture",
        name: "Corner picture",
        about: "Shows a picture or video in a corner",
        icon: "corners-in",
        group: Group::Picture,
        words: &[
            "add a corner picture",
            "picture in picture",
            "ilagay sa sulok",
        ],
        inputs: &[
            file(FileKind::Any, true),
            choice(
                "corner",
                "Corner",
                &[
                    ("clear", "Clear corner"),
                    ("top_left", "Top left"),
                    ("top_right", "Top right"),
                    ("bottom_left", "Bottom left"),
                    ("bottom_right", "Bottom right"),
                ],
                "clear",
            ),
            choice(
                "size",
                "Size",
                &[("small", "Small"), ("medium", "Medium"), ("big", "Big")],
                "medium",
            ),
            moment("at", "From"),
            text("phrase", "While saying", false),
            lasts(None),
        ],
        kinds: &[],
    },
    Action {
        id: "side_by_side",
        name: "Side by side",
        about: "Shows another video next to yours",
        icon: "text-columns",
        group: Group::Picture,
        words: &[
            "side by side with",
            "split screen with",
            "magkatabi kami ng",
        ],
        inputs: &[
            file(FileKind::Any, true),
            choice(
                "side",
                "Side",
                &[
                    ("auto", "Best side"),
                    ("left", "Left"),
                    ("right", "Right"),
                    ("top", "Top"),
                    ("bottom", "Bottom"),
                ],
                "auto",
            ),
            moment("at", "From"),
            text("phrase", "While saying", false),
            lasts(None),
        ],
        kinds: &[],
    },
    Action {
        id: "resize",
        name: "Bigger or smaller",
        about: "The title, sticker or picture you selected",
        icon: "arrows-out",
        group: Group::Picture,
        words: &[
            "make this title bigger",
            "make this title smaller",
            "make the sticker bigger",
            "make the name tag bigger",
            "palakihin itong sticker",
        ],
        inputs: &[
            choice(
                "size",
                "Size",
                &[("bigger", "Bigger"), ("smaller", "Smaller")],
                "bigger",
            ),
            choice(
                "what",
                "What",
                &[
                    ("selected", "The selected one"),
                    ("title", "Title"),
                    ("hook", "Hook"),
                    ("name_tag", "Name tag"),
                    ("end_card", "End card"),
                    ("text", "Text"),
                    ("sticker", "Sticker"),
                    ("picture", "Picture"),
                ],
                "selected",
            ),
            NAME,
            WHICH,
            moment("at", "At"),
        ],
        kinds: &[],
    },
    Action {
        id: "effect_strength",
        name: "Effect strength",
        about: "Makes the effect you selected stronger or softer",
        icon: "sliders-horizontal",
        group: Group::Picture,
        words: &["make this effect stronger", "make this effect softer"],
        inputs: &[
            choice(
                "change",
                "Change",
                &[("stronger", "Stronger"), ("softer", "Softer")],
                "stronger",
            ),
            moment("at", "At"),
        ],
        kinds: &[],
    },
    Action {
        id: "punch_ins",
        name: "Zooms",
        about: "In and out as you talk, or once where you say",
        icon: "magnifying-glass-plus",
        group: Group::Motion,
        words: &["add zooms", "punch-ins", "lagyan ng zoom"],
        inputs: &[
            STRENGTH,
            moment("at", "Only at"),
            text("phrase", "Only while saying", false),
            lasts(None),
        ],
        kinds: &[TalkingHeadShort, TalkingHeadLong, Podcast, Clips],
    },
    Action {
        id: "slow_motion",
        name: "Slow motion",
        about: "Slows a part down; captions stay on the words",
        icon: "timer",
        group: Group::Motion,
        words: &[
            "slow down",
            "make it slower",
            "play it slower",
            "make it slow motion",
            "play in slow motion",
            "bagalan",
        ],
        inputs: &[
            moment("from", "From"),
            moment("to", "To"),
            text("phrase", "While saying", false),
            number("speed", "Speed", 0.1, 0.9, 0.5),
        ],
        kinds: &[],
    },
    Action {
        id: "speed_up",
        name: "Speed up",
        about: "Plays a part faster; captions stay on the words",
        icon: "fast-forward",
        group: Group::Motion,
        words: &["speed up", "make it faster", "play faster", "bilisan"],
        inputs: &[
            moment("from", "From"),
            moment("to", "To"),
            text("phrase", "While saying", false),
            number("speed", "Speed", 1.1, 8.0, 2.0),
        ],
        kinds: &[],
    },
    Action {
        id: "speed_silence",
        name: "Speed up silence",
        about: "Fast-forwards the parts where nobody talks",
        icon: "skip-forward",
        group: Group::Motion,
        words: &[
            "speed up the silence",
            "speed up the boring parts",
            "make the silence faster",
            "bilisan ang tahimik",
        ],
        inputs: &[
            Input {
                id: "from",
                label: "Longer than",
                kind: InputKind::Seconds {
                    min: 1.0,
                    max: 60.0,
                    default: Some(2.0),
                },
                required: false,
            },
            number("speed", "Up to", 2.0, 16.0, 8.0),
        ],
        kinds: &[Tutorial, TalkingHeadLong],
    },
    Action {
        id: "transition",
        name: "Transition",
        about: "Blends one clip into the next",
        icon: "intersect",
        group: Group::Motion,
        words: &[
            "add transitions",
            "smooth transitions",
            "zoom transitions",
            "fade to black between clips",
            "remove the transitions",
            "lagyan ng transition",
        ],
        inputs: &[
            choice(
                "kind",
                "Kind",
                &[
                    ("crossfade", "Crossfade"),
                    ("dip", "Fade to black"),
                    ("fade_white", "Fade to white"),
                    ("blur", "Blur"),
                    ("slide_left", "Slide left"),
                    ("slide_right", "Slide right"),
                    ("slide_up", "Slide up"),
                    ("slide_down", "Slide down"),
                    ("zoom_in", "Zoom in"),
                    ("zoom_out", "Zoom out"),
                    ("spin", "Spin"),
                    ("whip", "Whip"),
                    ("wipe", "Wipe"),
                    ("circle", "Circle"),
                    ("split", "Split"),
                    ("glitch", "Glitch"),
                    ("flash", "Flash"),
                    ("light_leak", "Light leak"),
                    ("shake", "Shake"),
                    ("focus", "Focus"),
                    ("tiles", "Tiles"),
                    ("pixelate", "Pixelate"),
                    ("negative", "Negative"),
                    ("none", "None"),
                ],
                "crossfade",
            ),
            choice(
                "cuts",
                "Cuts",
                &[("every", "Every cut"), ("here", "This cut")],
                "every",
            ),
            moment("at", "At"),
        ],
        kinds: &[],
    },
    Action {
        id: "freeze",
        name: "Freeze",
        about: "Holds one moment still",
        icon: "snowflake",
        group: Group::Motion,
        words: &[
            "freeze the frame",
            "freeze here",
            "freeze the last frame",
            "i-freeze dito",
        ],
        inputs: &[
            moment("at", "At"),
            text("phrase", "While saying", false),
            lasts(Some(2.0)),
        ],
        kinds: &[],
    },
    Action {
        id: "reverse",
        name: "Reverse",
        about: "Plays a clip backwards",
        icon: "rewind",
        group: Group::Motion,
        words: &[
            "play it backwards",
            "reverse the clip",
            "i-reverse ang clip",
        ],
        inputs: &[
            moment("from", "From"),
            moment("to", "To"),
            choice(
                "sound",
                "Sound",
                &[("off", "Off"), ("on", "Backwards too")],
                "off",
            ),
        ],
        kinds: &[],
    },
    Action {
        id: "speed_ramp",
        name: "Speed ramp",
        about: "Speeds up and slows down smoothly",
        icon: "gauge",
        group: Group::Motion,
        words: &[
            "add a speed ramp",
            "velocity edit",
            "remove the speed ramp",
            "lagyan ng speed ramp",
        ],
        inputs: &[
            choice(
                "shape",
                "Curve",
                &[
                    ("fast_in", "Fast in"),
                    ("fast_out", "Fast out"),
                    ("slow_middle", "Dip"),
                    ("fast_middle", "Peak"),
                    ("pulse", "Pulse"),
                    ("none", "None"),
                ],
                "slow_middle",
            ),
            STRENGTH,
            moment("from", "From"),
            moment("to", "To"),
        ],
        kinds: &[],
    },
    Action {
        id: "steady",
        name: "Stabilize",
        about: "Takes the shake out",
        icon: "video-camera",
        group: Group::Motion,
        words: &[
            "stabilize the video",
            "make it steady",
            "remove the shake",
            "tanggalin ang alog",
        ],
        inputs: &[
            choice(
                "strength",
                "Strength",
                &[
                    ("soft", "Soft"),
                    ("medium", "Medium"),
                    ("strong", "Strong"),
                    ("off", "Off"),
                ],
                "medium",
            ),
            CLIPS,
        ],
        kinds: &[],
    },
    Action {
        id: "follow_me",
        name: "Follow me",
        about: "Keeps you in the middle of the picture",
        icon: "crosshair",
        group: Group::Motion,
        words: &["keep me in the middle", "follow my face", "sundan mo ako"],
        inputs: &[CLIPS],
        kinds: &[],
    },
    Action {
        id: "keep_moving",
        name: "Keep it moving",
        about: "The title or sticker you selected wiggles, floats or pulses",
        icon: "vibrate",
        group: Group::Motion,
        words: &["make this title wiggle", "make this title float"],
        inputs: &[
            choice(
                "move",
                "Move",
                &[
                    ("wiggle", "Wiggle"),
                    ("float", "Float"),
                    ("pulse", "Pulse"),
                    ("still", "Still"),
                ],
                "wiggle",
            ),
            moment("at", "At"),
        ],
        kinds: &[],
    },
    Action {
        id: "switch_camera",
        name: "Switch camera",
        about: "Shows another camera of the talk, or whoever speaks",
        icon: "user-focus",
        group: Group::Picture,
        words: &[
            "show the other camera here",
            "show whoever speaks",
            "switch cameras every 10 seconds",
            "ipakita yung kabilang camera",
        ],
        inputs: &[
            choice(
                "camera",
                "Camera",
                &[
                    ("other", "The other one"),
                    ("speaker", "Whoever speaks"),
                    ("turns", "In turns"),
                    ("1", "Camera 1"),
                    ("2", "Camera 2"),
                    ("3", "Camera 3"),
                    ("4", "Camera 4"),
                ],
                "other",
            ),
            Input {
                id: "every",
                label: "Change every",
                kind: InputKind::Seconds {
                    min: 3.0,
                    max: 120.0,
                    default: Some(10.0),
                },
                required: false,
            },
            moment("from", "From"),
            moment("to", "To"),
        ],
        kinds: &[Podcast, TalkingHeadLong, TalkingHeadShort, Clips],
    },
    Action {
        id: "change_shape",
        name: "Change ratio",
        about: "Vertical, wide, square or for the feed",
        icon: "frame-corners",
        group: Group::Shape,
        words: &["make it vertical", "gawing vertical"],
        inputs: &[
            choice("shape", "Ratio", &Canvas::SHAPES, "9:16"),
            choice(
                "fill",
                "Fill",
                &[
                    ("crop", "Crop"),
                    ("whole", "Whole picture, blurred sides"),
                    ("bars", "Whole picture, black bars"),
                ],
                "crop",
            ),
        ],
        kinds: &[],
    },
    Action {
        id: "fill_frame",
        name: "Fill the frame",
        about: "Shows the recording full size with captions over the picture",
        icon: "arrows-out",
        group: Group::Shape,
        words: &[
            "fill the frame",
            "make the screen bigger",
            "fullscreen",
            "sagarin sa screen",
        ],
        inputs: &[],
        kinds: &[Tutorial],
    },
    Action {
        id: "fill_sides",
        name: "Fill the sides",
        about: "Blur, a color or a picture where the video does not reach",
        icon: "paint-bucket",
        group: Group::Shape,
        words: &[
            "blur the sides",
            "fill the black bars with blur",
            "i-blur ang gilid",
        ],
        inputs: &[
            choice(
                "fill",
                "Fill",
                &[("blur", "Blur"), ("color", "Color"), ("picture", "Picture")],
                "blur",
            ),
            COLOR,
            file(FileKind::Picture, false),
        ],
        kinds: &[],
    },
    Action {
        id: "remove",
        name: "Remove",
        about: "Takes off a title, picture, zoom and more",
        icon: "trash",
        group: Group::Make,
        words: &[
            "remove the title",
            "remove the picture",
            "remove the zooms",
            "remove the sound effects",
            "undo the blur",
            "tanggalin yung title",
        ],
        inputs: &[
            choice(
                "what",
                "What",
                &[
                    ("title", "Title"),
                    ("hook", "Hook"),
                    ("name_tag", "Name tag"),
                    ("end_card", "End card"),
                    ("text", "Text"),
                    ("sticker", "Sticker"),
                    ("picture", "Picture"),
                    ("zooms", "Zooms"),
                    ("sounds", "Sound effects"),
                    ("blur", "Blur"),
                    ("bars", "Black bars"),
                    ("captions", "Captions"),
                    ("music", "Music"),
                    ("filter", "Filter"),
                    ("effect", "Effect"),
                    ("transitions", "Transitions"),
                ],
                "title",
            ),
            NAME,
            WHICH,
            moment("at", "At"),
        ],
        kinds: &[],
    },
    Action {
        id: "move",
        name: "Move",
        about: "Puts captions, a title or a picture somewhere else",
        icon: "arrows-out",
        group: Group::Make,
        words: &[
            "move the captions up",
            "put the captions at the top",
            "keep the captions off my face",
            "move the title lower",
            "ilipat ang captions sa taas",
        ],
        inputs: &[
            choice(
                "what",
                "What",
                &[
                    ("captions", "Captions"),
                    ("title", "Title"),
                    ("hook", "Hook"),
                    ("name_tag", "Name tag"),
                    ("end_card", "End card"),
                    ("text", "Text"),
                    ("sticker", "Sticker"),
                    ("picture", "Picture"),
                ],
                "captions",
            ),
            choice(
                "to",
                "To",
                &[
                    ("top", "Top"),
                    ("middle", "Middle"),
                    ("bottom", "Bottom"),
                    ("left", "Left"),
                    ("right", "Right"),
                    ("higher", "Higher"),
                    ("lower", "Lower"),
                    ("clear", "Off the face"),
                ],
                "bottom",
            ),
            NAME,
            WHICH,
            moment("at", "At"),
        ],
        kinds: &[],
    },
    Action {
        id: "start_over",
        name: "Start over",
        about: "Goes back to the first draft; Undo brings this back",
        icon: "arrow-counter-clockwise",
        group: Group::Make,
        words: &["start over", "make it from scratch", "ibalik sa umpisa"],
        inputs: &[],
        kinds: &[],
    },
    Action {
        id: "check_video",
        name: "Check video",
        about: "Looks for lost words, covered faces and sound problems",
        icon: "check-circle",
        group: Group::Check,
        words: &["check the video", "i-check mo", "check for problems"],
        inputs: &[choice(
            "listen",
            "Listen to it",
            &[("no", "No"), ("yes", "Yes, takes minutes")],
            "no",
        )],
        kinds: &[],
    },
];

pub(super) fn choice_label(action: &str, input: &str, id: &str) -> &'static str {
    let kind = &super::find(action)
        .and_then(|action| action.inputs.iter().find(|i| i.id == input))
        .expect("a listed input")
        .kind;
    match kind {
        InputKind::Choice { options, .. } => options
            .iter()
            .find(|(known, _)| *known == id)
            .map_or("", |(_, label)| *label),
        _ => "",
    }
}

/// Where the first draft of an edit is.
enum Draft {
    /// Among the saved versions.
    Saved(Box<Project>),
    /// The recipe made one, and it is no longer among them.
    Gone,
    /// Nothing made one: the edit was put together by hand.
    Never,
}

fn first_draft(scene: &Scene) -> Result<Draft> {
    let made = |p: &Project| p.markers.iter().any(|m| m.note.starts_with(SUMMARY_PREFIX));
    let saved = scene.ws.snapshots(scene.dir())?;
    let versions = saved.iter().map(PathBuf::as_path).chain([scene.file]);
    // A recipe saves an empty project first. Without a version before it, the first one with the
    // recipe's notes can be a later one: the oldest versions go when there are many, and a copied
    // project starts without any.
    let mut older = false;
    for version in versions.filter_map(|file| Project::load(file).ok()) {
        if made(&version) && version.duration() > 0.0 {
            return Ok(match older {
                true => Draft::Saved(version.into()),
                false => Draft::Gone,
            });
        }
        older = true;
    }
    Ok(match made(scene.project) {
        true => Draft::Gone,
        false => Draft::Never,
    })
}

/// Goes back to the draft the recipe made. While the first saved versions are still there that is
/// the very same draft; after that the recipe runs again on the same recordings.
pub(super) fn start_over(edit: &mut Edit) -> Result<Report> {
    let now = edit.scene.project;
    let draft = match first_draft(edit.scene)? {
        Draft::Saved(draft) => *draft,
        Draft::Gone => again(edit)?,
        Draft::Never => {
            bail!("There is no first draft to go back to. Undo takes back one change at a time.")
        }
    };
    // Files somebody added to the project change nothing in the edit.
    let same = Project {
        name: now.name.clone(),
        assets: now.assets.clone(),
        sources: now.sources.clone(),
        faces: now.faces.clone(),
        cameras: now.cameras.clone(),
        ..draft.clone()
    };
    if same == *now {
        return nothing("This still is the first draft.");
    }
    edit.p = Project {
        name: now.name.clone(),
        ..draft
    };
    edit.look_at = Some(0.0);
    Ok(("Back to the first draft".into(), None))
}

/// Bytes the speech model needs before [`start_over`] can run the recipe again.
pub(super) fn start_over_downloads(scene: &Scene) -> Option<u64> {
    if !matches!(first_draft(scene), Ok(Draft::Gone)) {
        return None;
    }
    let p = scene.project;
    let listens = |asset: &&Asset| match asset.role {
        AssetRole::Source | AssetRole::Voice => {
            asset.has_audio && !matches!(p.kind, Vlog | Promo | Clips)
        }
        AssetRole::Music => p.kind == VideoKind::MusicVideo,
        _ => false,
    };
    // The sample recording and VeeCut's own voices bring their words along.
    let unknown = |asset: &&Asset| {
        let file = p.asset_path(scene.dir(), asset);
        recipes::sample::transcript(&file, &asset.id).is_none()
            && speak::words_of(&file, &asset.id).is_none()
    };
    p.assets.iter().filter(listens).find(unknown)?;
    transcribe::download_size(&recipes::transcribe_options(None).ok()?)
}

/// Runs the recipe for this kind of video on the same recordings and takes over its draft.
fn again(edit: &mut Edit) -> Result<Project> {
    let (ws, dir) = (edit.scene.ws, edit.scene.dir());
    let p = &edit.p;
    if p.kind == VideoKind::Clips {
        bail!("This clip was cut from a longer video. Make the clips again from that recording.");
    }
    let of = |role: AssetRole| {
        p.assets
            .iter()
            .filter(move |asset| asset.role == role)
            .map(|asset| p.asset_path(dir, asset))
            .collect::<Vec<_>>()
    };
    let request = EditRequest {
        sources: of(AssetRole::Source),
        broll: [of(AssetRole::Broll), of(AssetRole::Image)].concat(),
        music: of(AssetRole::Music).into_iter().next(),
        voice: of(AssetRole::Voice).into_iter().next(),
        canvas: Some(p.canvas.clone()),
        name: Some(p.name.clone()),
        render: false,
        ..EditRequest::new(p.kind)
    };
    let report = recipes::edit_until(
        ws,
        &request,
        edit.progress,
        &mut |_| bail!("Starting over does not make new pictures."),
        edit.stop,
    )?;
    let made = report.projects.first().context("the recipe made nothing")?;
    let taken = take_over(edit, made);
    // The recipe's own folder was only a place to work in.
    for folder in &report.projects {
        let _ = std::fs::remove_dir_all(folder);
    }
    taken
}

/// The draft in the folder `made`, for the folder of this edit, with its words in
/// `edit.transcripts`. A recording keeps the id it has here, unless other words were heard in it
/// this time: undo goes back to an edit that still needs the old ones.
fn take_over(edit: &mut Edit, made: &Path) -> Result<Project> {
    let dir = edit.scene.dir();
    let draft = Project::load(&made.join(PROJECT_FILE))?;
    let load = |folder: &Path| -> Result<Vec<(String, Transcript)>> {
        let named = |file: &PathBuf| {
            let name = file.file_name().context("a transcript has a name")?;
            Ok((name.to_string_lossy().into_owned(), Transcript::load(file)?))
        };
        Transcript::paths(folder)?.iter().map(named).collect()
    };
    let saved = load(dir).unwrap_or_default();
    let words = load(made)?;
    let real = |file: PathBuf| std::fs::canonicalize(&file).unwrap_or(file);
    let known: Vec<(String, PathBuf)> = (edit.p.assets.iter())
        .map(|asset| (asset.id.clone(), real(edit.p.asset_path(dir, asset))))
        .collect();
    let mut ids: BTreeMap<String, String> = BTreeMap::new();
    for asset in &draft.assets {
        let file = real(draft.asset_path(made, asset));
        let heard = words.iter().find(|(_, words)| words.asset == asset.id);
        let fits = |id: &String| {
            let old = saved.iter().find(|(_, words)| words.asset == *id);
            heard.zip(old).is_none_or(|((_, new), (_, old))| {
                let same = Transcript {
                    asset: id.clone(),
                    ..new.clone()
                };
                same == *old
            })
        };
        let free = |id: &String| !ids.values().any(|taken| taken == id);
        let here = known.iter().filter(|(_, path)| *path == file);
        let id = here
            .map(|(id, _)| id)
            .find(|id| free(id) && fits(id))
            .cloned();
        let id = id.unwrap_or_else(|| {
            let taken = |id: &String| {
                known.iter().any(|(known, _)| known == id)
                    || saved.iter().any(|(_, words)| words.asset == *id)
                    || !free(id)
            };
            let mut new = (1..).map(|n| format!("asset-{n}")).filter(|id| !taken(id));
            new.next().expect("numbers go on")
        });
        ids.insert(asset.id.clone(), id);
        // What the recipe made in its own folder, as the masks of a cut-out, goes with the draft.
        if let Ok(inside) = file.strip_prefix(real(made.to_path_buf())) {
            let to = dir.join(inside);
            if let Some(folder) = to.parent().filter(|_| !to.exists()) {
                std::fs::create_dir_all(folder)?;
                std::fs::copy(&file, &to)
                    .with_context(|| format!("copying {}", inside.display()))?;
            }
        }
    }
    let words = words.into_iter().map(|(_, mut words)| {
        if let Some(id) = ids.get(&words.asset) {
            words.asset.clone_from(id);
        }
        words
    });
    let words: Vec<Transcript> = words.collect();
    // The words of the first recording are in `transcript.json`, where people and agents look.
    const MAIN: &str = "transcript.json";
    let stays = |(name, old): &(String, Transcript)| {
        name == MAIN && words.iter().any(|words| words.asset == old.asset)
    };
    let mut main = saved.iter().any(stays);
    edit.transcripts.clear();
    for words in words {
        let name = match saved.iter().find(|(_, old)| old.asset == words.asset) {
            Some((name, _)) => name.clone(),
            None if !std::mem::replace(&mut main, true) => MAIN.to_string(),
            None => format!("transcript-{}.json", words.asset),
        };
        edit.transcripts.push((name, words));
    }
    renamed(&draft, &ids)
}

/// `p` with other ids for its assets, wherever it names one.
fn renamed(p: &Project, ids: &BTreeMap<String, String>) -> Result<Project> {
    fn walk(value: &mut Value, ids: &BTreeMap<String, String>) {
        match value {
            Value::Object(fields) => {
                for (name, value) in fields {
                    match value {
                        Value::String(id) if name == "asset" => {
                            if let Some(new) = ids.get(id) {
                                id.clone_from(new);
                            }
                        }
                        value => walk(value, ids),
                    }
                }
            }
            Value::Array(list) => list.iter_mut().for_each(|value| walk(value, ids)),
            _ => {}
        }
    }
    let new = |id: String| ids.get(&id).cloned().unwrap_or(id);
    let mut p = p.clone();
    for asset in &mut p.assets {
        asset.id = new(std::mem::take(&mut asset.id));
    }
    p.faces = p
        .faces
        .into_iter()
        .map(|(id, faces)| (new(id), faces))
        .collect();
    p.cameras = p
        .cameras
        .into_iter()
        .map(|(id, camera)| (new(id), camera))
        .collect();
    p.sources = p
        .sources
        .into_iter()
        .map(|(id, source)| (new(id), source))
        .collect();
    let mut value = serde_json::to_value(&p)?;
    walk(&mut value, ids);
    Ok(serde_json::from_value(value)?)
}

/// Problems a viewer would notice, in plain words, found without rendering anything.
pub(super) fn problems(edit: &Edit) -> Vec<String> {
    let p = &edit.p;
    let dir = edit.scene.dir();
    let mut found = Vec::new();
    let end = edit.length();
    let missing = relink::missing(p, dir);
    if !missing.is_empty() {
        let names: Vec<String> = missing
            .iter()
            .map(|asset| {
                asset
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        found.push(format!(
            "{} cannot be found: {}.",
            count(names.len(), "file"),
            names.join(", ")
        ));
    }
    if p.duration() > end + 0.3 {
        found.push(format!(
            "Something runs on for {} after the picture ends, over black.",
            super::seconds(p.duration() - end)
        ));
    }
    let mut graphics = edit.graphics();
    found.extend(no_room(&hidden_captions(&mut graphics, p)));
    let size = (p.canvas.width, p.canvas.height);
    for track in p
        .tracks
        .iter()
        .filter(|t| !t.hidden && matches!(t.kind, TrackKind::Text | TrackKind::Overlay))
    {
        for item in &track.items {
            let (place, what) = match &item.body {
                ItemBody::Text(text) => (
                    graphics.text_box(&p.canvas, item, size),
                    quote(&text.text.replace('*', ""), 30),
                ),
                ItemBody::Clip(clip) => (clip.frame, super::picture::file_name(p, &clip.asset)),
                _ => continue,
            };
            let Some(place) = place else { continue };
            let covered = graphics::faces_between(p, item.start, item.end())
                .iter()
                .any(|face| {
                    let w = (place.x + place.w).min(face.x + face.w) - place.x.max(face.x);
                    let h = (place.y + place.h).min(face.y + face.h) - place.y.max(face.y);
                    w > 0.0 && h > 0.0 && w * h > 0.15 * face.w * face.h
                });
            if covered {
                found.push(format!("{what} covers the face at {}.", clock(item.start)));
            }
        }
    }
    found.extend(clipped_words(dir, p));
    let flagged = footage::blocking_sources(p).len();
    if flagged > 0 {
        found.push(format!(
            "{} a rights check before the final export.",
            match flagged {
                1 => "1 file needs".to_string(),
                n => format!("{n} files need"),
            }
        ));
    }
    found
}

/// Words a cut goes through.
fn clipped_words(dir: &Path, p: &Project) -> Vec<String> {
    const LOST: f64 = 0.12;
    let mut lost = Vec::new();
    for transcript in recipes::heard(dir, p).unwrap_or_default() {
        let spans = voices::of(p, &transcript.asset);
        transcript.visit_words(&spans, |span, i, start, _| {
            let (word, span) = (&transcript.words[i], &spans[span]);
            let gone = (word.end - span.src_out).max(span.src_in - word.start);
            // The next clip may go on exactly where this one stops.
            let goes_on = spans.iter().any(|other| {
                (other.src_in - span.src_out).abs() < 0.02 && word.end > span.src_out
                    || (span.src_in - other.src_out).abs() < 0.02 && word.start < span.src_in
            });
            if gone > LOST.max((word.end - word.start) * 0.3) && !goes_on {
                lost.push((start, word.text.clone()));
            }
        });
    }
    lost.sort_by(|a, b| a.0.total_cmp(&b.0));
    lost.iter()
        .take(3)
        .map(|(at, word)| format!("A cut goes through {} at {}.", quote(word, 30), clock(*at)))
        .collect()
}

/// When the captions start that do not show, because every place would cover a face or a text.
pub(super) fn hidden_captions(graphics: &mut crate::graphics::Graphics, p: &Project) -> Vec<f64> {
    let pages = graphics.caption_placements(p);
    let hidden = pages.iter().filter(|page| page.face == FaceFit::Hidden);
    hidden.map(|page| page.start).collect()
}

pub(super) fn no_room(hidden: &[f64]) -> Option<String> {
    let first = clock(*hidden.first()?);
    let captions = match hidden.len() {
        1 => "1 caption has".to_string(),
        n => format!("{n} captions have"),
    };
    Some(format!(
        "{captions} no room beside the face or text, the first at {first}."
    ))
}

pub(super) fn check_video(edit: &mut Edit) -> Result<Report> {
    let mut found = problems(edit);
    let dir = edit.scene.dir();
    if edit.values.choice("listen") == "yes" {
        (edit.progress)("Exporting a test copy to listen to");
        let folder = tempfile::tempdir().context("making a place for the test copy")?;
        let file = folder.path().join("check.mp4");
        let options = RenderOptions::for_canvas(&edit.p.canvas, Quality::Draft);
        let stop = edit.stop;
        let made = render::export(&edit.p, dir, &file, &options, &mut |_| !stop.is_stopped())?;
        found.extend(qa::check_with(&file, made.loudness)?.problems);
        if Said::saved(dir, &edit.p).is_some() {
            let words = qa::check_words(
                &edit.p,
                dir,
                &file,
                &recipes::transcribe_options(None)?,
                edit.progress,
                edit.stop,
            )?;
            if words.missing > 0 {
                found.push(format!(
                    "{} of {} words cannot be heard, the first at {}.",
                    words.missing,
                    words.expected,
                    words
                        .issues
                        .iter()
                        .find(|issue| issue.missing)
                        .map(|issue| clock(issue.at))
                        .unwrap_or_default()
                ));
            }
        }
    } else if relink::missing(&edit.p, dir).is_empty() {
        (edit.progress)("Checking the sound");
        let wav = tempfile::NamedTempFile::new().context("making a place for the sound")?;
        render::mix_audio(&edit.p, dir, wav.path(), None, true)?;
        let loud = qa::loudness(wav.path())?;
        let target = edit.p.audio.target_lufs;
        match loud.integrated_lufs.filter(|lufs| *lufs > -60.0) {
            None => found.push("The video has no sound.".into()),
            Some(lufs) if (lufs - target).abs() > 2.0 => found.push(format!(
                "The sound is {} than usual for social media.",
                if lufs < target { "quieter" } else { "louder" }
            )),
            Some(_) => {}
        }
    }
    found.extend(recipes::open_notes(&edit.p).map(|(_, words)| words.to_owned()));
    let title = match found.len() {
        0 => "Nothing to fix".to_string(),
        n => count(n, "thing") + " to check",
    };
    edit.warnings = found;
    Ok((title, Some(String::new())))
}
