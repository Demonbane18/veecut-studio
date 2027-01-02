//! What a request asks of the clip, colour, picture and sound actions. As strict as the rest of
//! [`super::understand`]: a word none of them has a place for sends the request to an agent.

use super::Inputs;
use super::understand::{Ask, Lexeme, Reader, Slot};
use crate::project::{AssetKind, Color, ItemBody, Project, SCENERY};
use crate::speak;

type Names = &'static [(&'static str, &'static str)];

const LOOKS: Names = &[
    ("BLACKWHITE", "silver"),
    ("NOIR", "noir"),
    ("VINTAGE", "vintage"),
    ("SUNSET", "sunset"),
    ("GOLDEN", "golden"),
    ("NINETIES", "nineties"),
    ("PASTEL", "pastel"),
    ("FADED", "faded"),
];
/// Everyday words that only name a look beside a word such as filter, color or look.
pub(super) const TINTS: Names = &[
    ("FILM", "film"),
    ("OCEAN", "ocean"),
    ("MOODY", "drama"),
    ("ROSY", "rosy"),
    ("PEACH", "peach"),
    ("MINT", "mint"),
    ("ARCTIC", "arctic"),
    ("FOREST", "forest"),
];
/// And these only beside the word filter.
const FILTERS: Names = &[
    ("FADE", "faded"),
    ("NIGHT", "night"),
    ("BRIGHT", "bright"),
    ("CLEAN", "clean"),
    ("CINEMATIC", "cinema"),
    ("WARM", "golden"),
    ("COOL", "arctic"),
];
const COLORS: Names = &[
    ("BRIGHT", "brighter"),
    ("DARK", "darker"),
    ("WARM", "warmer"),
    ("COOL", "cooler"),
    ("VIVID", "more_color"),
    ("DULL", "less_color"),
    ("SHARP", "sharper"),
];
const EFFECTS: Names = &[
    ("VHS", "vhs"),
    ("SHAKE", "shake"),
    ("GLITCH", "glitch"),
    ("GRAIN", "grain"),
    ("GLOW", "glow"),
    ("LEAK", "light_leak"),
    ("FLICKER", "flicker"),
    ("PULSE", "pulse"),
    ("ZOOMBLUR", "zoom_blur"),
    ("FISHEYE", "fisheye"),
    ("MOSAIC", "mosaic"),
    ("NEON", "neon"),
    ("VIGNETTE", "vignette"),
    ("DUST", "dust"),
    ("SCANLINES", "scanlines"),
    ("SKETCH", "sketch"),
    ("HALFTONE", "halftone"),
    ("POSTERIZE", "posterize"),
    ("DUOTONE", "duotone"),
];
const TRANSITIONS: Names = &[
    ("CROSSFADE", "crossfade"),
    ("FADEBLACK", "dip"),
    ("FADEWHITE", "fade_white"),
    ("FADE", "crossfade"),
    ("SLIDE", "slide_left"),
    ("SLIDEUP", "slide_up"),
    ("SLIDEDOWN", "slide_down"),
    ("DETACH", "split"),
    ("SPIN", "spin"),
    ("WHIP", "whip"),
    ("WIPE", "wipe"),
    ("CIRCLE", "circle"),
    ("FLASH", "flash"),
    ("GLITCH", "glitch"),
    ("SHAKE", "shake"),
    ("LEAK", "light_leak"),
    ("MOSAIC", "pixelate"),
    ("ZOOM", "zoom_in"),
    ("ZOOMOUT", "zoom_out"),
    ("HIDE", "blur"),
];
const VOICES: Names = &[
    ("ROBOT", "robot"),
    ("DEEP", "deep"),
    ("HIGHVOICE", "high"),
    ("PHONECALL", "phone"),
    ("MEGAPHONE", "megaphone"),
    ("RADIO", "radio"),
    ("ECHO", "echo"),
    ("CAVE", "cave"),
    ("UNDERWATER", "underwater"),
];
const CORNERS: [&str; 4] = ["top_left", "top_right", "bottom_left", "bottom_right"];

/// Seconds as an input, in thousandths.
pub(super) fn time(t: f64) -> String {
    ((t * 1000.0).round() / 1000.0).to_string()
}

impl Ask<'_> {
    fn has(&self, meaning: &str) -> bool {
        self.rest.contains(meaning)
    }

    /// Takes words that say nothing new here.
    fn skip(&mut self, meanings: &[&str]) {
        for meaning in meanings {
            self.take(meaning);
        }
    }

    /// Takes the one word of `names` that is there. None without any, or with two.
    fn named(&mut self, names: Names) -> Option<&'static str> {
        let mut found = names.iter().filter(|(word, _)| self.has(word));
        let (Some(&(word, value)), None) = (found.next(), found.next()) else {
            return None;
        };
        self.take(word);
        Some(value)
    }

    /// The inputs, when every word and value had a place.
    fn done(&mut self) -> Option<Inputs> {
        (self.rest.is_empty() && self.slots.is_empty()).then(|| std::mem::take(&mut self.inputs))
    }

    fn strength(&mut self) {
        let soft = ["BIT", "LIGHT", "GENTLE", "MINIMAL"].map(|word| self.take(word));
        let soft = soft.contains(&true);
        if self.take("STRONG") {
            self.set("strength", "strong".into());
        } else if soft {
            self.set("strength", "soft".into());
        }
    }

    /// `selected`: something is, so the whole video has to be asked for.
    fn clips(&mut self, this: bool, selected: bool) {
        if this | self.take("clip") {
            self.set("clips", "this".into());
        } else if (self.take("ALL") | self.take("EACHCUT") | self.take("clips")) && selected {
            self.set("clips", "all".into());
        }
    }

    /// "for 2 seconds", "2 seconds"
    fn lasts(&mut self) -> Option<f64> {
        match self.pull(|s| matches!(s, Slot::For(_) | Slot::Length(_, false)))? {
            Slot::For(d) | Slot::Length(d, _) => Some(d),
            _ => None,
        }
    }

    /// A stretch, into `from` and `to`: "from 0:05 to 0:08", "at 0:05 for 2 seconds". A moment
    /// alone lasts `usual`. False when there is a time that is no stretch.
    fn stretch(&mut self, here: f64, usual: Option<f64>) -> bool {
        let at = match self.pull(|s| matches!(s, Slot::Range(..) | Slot::At(_) | Slot::Here)) {
            None => return true,
            Some(Slot::Range(a, b)) => {
                self.set("from", time(a));
                self.set("to", time(b));
                return true;
            }
            Some(Slot::At(t)) => t,
            Some(_) => here,
        };
        let Some(lasts) = self.lasts().or(usual) else {
            return false;
        };
        self.set("from", time(at));
        self.set("to", time(at + lasts));
        true
    }

    /// [`Ask::stretch`], where a moment alone means the clip on screen then.
    fn clip_or_stretch(&mut self, project: &Project, here: f64) -> bool {
        let long = |s: &Slot| matches!(s, Slot::For(_) | Slot::Length(..));
        if !self.slots.iter().any(long)
            && let Some(Slot::At(t)) = self.pull(|s| matches!(s, Slot::At(_)))
        {
            let Some((_, item)) = project.main_at(t) else {
                return false;
            };
            self.set("from", time(item.start));
            self.set("to", time(item.end()));
            return true;
        }
        self.stretch(here, None)
    }

    /// The moment something starts, into `at`, and how long it lasts, into `seconds`.
    fn start(&mut self) {
        match self.pull(|s| matches!(s, Slot::At(_) | Slot::Here | Slot::Range(..))) {
            Some(Slot::At(t)) => self.set("at", time(t)),
            Some(Slot::Range(a, b)) => {
                self.set("at", time(a));
                self.set("seconds", time(b - a));
            }
            _ if self.take("ATSTART") => self.set("at", "0".into()),
            _ => {}
        }
        if let Some(d) = self.lasts() {
            self.set("seconds", time(d));
        }
    }

    fn phrase(&mut self) {
        if let Some(Slot::Spoken(text)) = self.pull(|s| matches!(s, Slot::Spoken(_))) {
            self.set("phrase", text);
        }
    }

    fn file(&mut self, fits: impl Fn(AssetKind) -> bool) -> bool {
        match self.pull(|s| matches!(s, Slot::File(_, kind) if fits(*kind))) {
            Some(Slot::File(file, _)) => {
                self.set("file", file);
                true
            }
            _ => false,
        }
    }
}

/// None when `id` is no action of this file, else what the request says about it.
pub(super) fn inputs(
    reader: &Reader,
    id: &str,
    ask: &mut Ask,
    this: bool,
) -> Option<Option<Inputs>> {
    let scene = reader.scene;
    let project = scene.project;
    let selected = !scene.selection.is_empty();
    // "Play the part where I say salamat backwards"
    if ["reverse", "mute"].contains(&id)
        && let Some(Slot::Spoken(text)) = ask.pull(|s| matches!(s, Slot::Spoken(_)))
    {
        let Some((a, b)) = reader.said()?.once(&text, scene.at).ok() else {
            return Some(None);
        };
        ask.slots.push(Slot::Range(a, b));
    }
    let fits = match id {
        "voice_over" => voice_over(reader, ask, this),
        "clean_voice" => clean_voice(ask, this, selected),
        "voice_effect" => voice_effect(ask, scene.at),
        "volume" => volume(ask, project),
        "mute" => mute(ask, project, scene.at),
        "clip_sound" => {
            let apart = ask.take("DETACH") | ask.has("OWNTRACK");
            let sound = ask.take("AUDIO") | ask.take("SOUND") | ask.take("VOICE");
            ask.skip(&["OWNTRACK", "TIMELINE", "clip", "ADD", "pull"]);
            ask.clips(this, selected);
            apart && sound
        }
        "save_sound" => {
            let format = ask.named(&[("mp3", "mp3"), ("m4a", "m4a"), ("wav", "wav")]);
            let save = ask.take("SAVE") | (format.is_some() && ask.take("DETACH"));
            let sound = ask.take("AUDIO") | ask.take("SOUND");
            let only = ask.take("ONLY");
            ask.skip(&["file", "SAVE", "ALL", "DETACH"]);
            if let Some(format) = format {
                // "Give me just the audio as mp3"
                ask.take("ADD");
                ask.set("format", format.into());
            }
            (save && sound) || format.is_some() && (save || sound || only)
        }
        "filter" => {
            // "Make the photos black and white", where they are the video.
            let main = project.main().items.iter().filter_map(|item| item.clip());
            let mut assets = main.filter_map(|clip| project.asset(&clip.asset));
            if assets.any(|asset| asset.kind == AssetKind::Image) {
                ask.take("PICTURE");
            }
            filter(ask, this, selected)
        }
        "colors" => colors(ask, this, selected),
        "smooth_skin" => smooth_skin(ask, this, selected),
        "effect" => effect(ask, scene.at, super::length(project)),
        "mirror" => {
            let over = ask.take("UPSIDEDOWN");
            let flip = ask.take("MIRROR") | over;
            ask.skip(&["MAKE", "SIDEWAYS", "PICTURE"]);
            ask.clips(this, selected);
            if over {
                ask.set("way", "upside_down".into());
            }
            flip
        }
        "crop_to" => crop(ask, this, selected),
        "corner_picture" => corner(ask),
        "side_by_side" => {
            let beside = ask.take("SIDEBYSIDE");
            ask.skip(&[
                "EACHHALF", "ADD", "MAKE", "USE", "PICTURE", "BROLL", "clip", "FACE",
            ]);
            let side = |s: &Slot| matches!(s, Slot::Area("left" | "right" | "top" | "bottom"));
            if let Some(Slot::Area(side)) = ask.pull(side) {
                ask.set("side", side.into());
            }
            ask.start();
            beside && ask.file(|kind| kind != AssetKind::Audio)
        }
        "transition" => transition(ask, this),
        "freeze" => {
            // "Pause at 0:24" holds the picture; "cut the pause at 0:24" does not.
            let when = ask.slots.iter().any(|s| matches!(s, Slot::At(_)));
            let pause = when && !ask.has("REMOVE") && ask.take("PAUSE");
            // "Stop the video at 0:20" may also end it there. "For 2 seconds" says it goes on.
            let lasts = ask.slots.iter().any(|s| matches!(s, Slot::For(_)));
            let stops = lasts && ask.take("STOPVIDEO");
            let holds = ask.take("FREEZE") | pause | stops;
            ask.skip(&["ADD", "MAKE", "PICTURE", "clip"]);
            let end = super::length(project);
            if ask.take("LASTFRAME") | ask.take("ATEND") {
                ask.set("at", time(end));
            } else if ask.take("FIRSTFRAME") {
                ask.set("at", "0".into());
            }
            ask.phrase();
            ask.start();
            holds
        }
        "reverse" => {
            let back = ask.take("REVERSE");
            if ask.take("SOUND") | ask.take("AUDIO") {
                ask.set("sound", "on".into());
            }
            ask.skip(&["play", "MAKE", "clip"]);
            // The whole of an edit with cuts would also have to change their order.
            if project.main().items.len() == 1 {
                ask.take("ALL");
            }
            back && ask.clip_or_stretch(project, scene.at)
        }
        "speed_ramp" => {
            let velocity = ask.take("VELOCITY");
            let ramp = ask.take("RAMP") | velocity;
            let shape = ask.named(&[
                ("FASTIN", "fast_in"),
                ("FASTOUT", "fast_out"),
                ("SLOWMIDDLE", "slow_middle"),
                ("FASTMIDDLE", "fast_middle"),
                ("PULSE", "pulse"),
            ]);
            // "Make it slow then fast" is a ramp by itself.
            let ramp = ramp || shape.is_some_and(|shape| shape != "pulse");
            if ask.take("REMOVE") {
                ask.set("shape", "none".into());
            } else if let Some(shape) = shape.or(velocity.then_some("pulse")) {
                ask.set("shape", shape.into());
            }
            ask.skip(&["ADD", "MAKE", "USE", "EFFECT", "SMOOTH", "clip", "SPEED"]);
            ask.strength();
            ramp && ask.clip_or_stretch(project, scene.at)
        }
        "steady" => {
            let shaky = ask.take("STEADY") | (ask.has("REMOVE") && ask.take("SHAKE"));
            ask.skip(&[
                "MAKE", "ADD", "REMOVE", "LESS", "FIX", "BROLL", "PICTURE", "kuha", "camera",
            ]);
            ask.strength();
            ask.clips(this, selected);
            shaky
        }
        "follow_me" => {
            let follow = ask.take("FOLLOW");
            ask.skip(&["MAKE", "camera", "ALL", "always"]);
            ask.clips(this, selected);
            follow
        }
        "switch_camera" => {
            let which = ask.named(&[
                ("OTHERCAM", "other"),
                ("WHOSPEAKS", "speaker"),
                ("CAMTURNS", "turns"),
                ("CAM1", "1"),
                ("CAM2", "2"),
                ("CAM3", "3"),
                ("CAM4", "4"),
            ]);
            // "Switch to" is how people ask for the beat as well.
            let change = ask.take("MAKE") | ask.take("SYNC");
            let camera = ["camera", "cameras", "cam", "cams", "angle", "angles"];
            let camera = camera.into_iter().filter(|word| ask.take(word)).count() > 0;
            ask.skip(&["ADD", "USE", "FOLLOW"]);
            // "Every 10 seconds"
            let every = ask.has("ALL") && !matches!(which, Some("other" | "speaker"));
            let every = every.then(|| ask.lasts()).flatten();
            ask.take("ALL");
            if let Some(every) = every {
                ask.set("every", time(every));
            }
            let which = match which {
                Some(which) => Some(which),
                None if every.is_some() => Some("turns"),
                None => (change && camera).then_some("other"),
            };
            if let Some(which) = which {
                ask.set("camera", which.into());
            }
            // One moment is where it starts.
            match ask.pull(|s| matches!(s, Slot::Range(..) | Slot::At(_) | Slot::Here)) {
                Some(Slot::Range(a, b)) => {
                    ask.set("from", time(a));
                    ask.set("to", time(b));
                }
                Some(Slot::At(t)) => {
                    ask.set("from", time(t));
                    if let Some(long) = ask.lasts() {
                        ask.set("to", time(t + long));
                    }
                }
                Some(_) => {
                    if let Some(long) = ask.lasts() {
                        ask.set("from", time(scene.at));
                        ask.set("to", time(scene.at + long));
                    }
                }
                None => {}
            }
            which.is_some() && (every.is_none() || camera || which == Some("turns"))
        }
        "cut_to_beat" => {
            let on = ask.take("ONBEAT");
            let beat = ask.take("BEAT") | ask.take("WHEREBEAT") | on;
            let song = ask.take("MUSIC") | playing(ask, project) | beat;
            let sync = ask.take("SYNC") | on;
            // "Trim the video to match the song" is about how long it is.
            let cuts = ask.take("REMOVE")
                | (beat && ask.take("TRIM"))
                | ask.take("shots")
                | ask.take("clip")
                | ask.take("clips")
                | ask.take("EACHCUT")
                | ask.take("TRANSITION");
            let whole = ask.take("CUTTOBEAT");
            ask.skip(&["MAKE", "ALL", "TO"]);
            whole || (song && sync && cuts)
        }
        "cut_faster" => {
            let more = ask.take("MORECUTS");
            ask.skip(&["MAKE", "ALL", "TO"]);
            more
        }
        "beat_marks" => {
            let beat = ask.take("BEAT");
            let mark = ask.take("MARK");
            let timeline = ask.take("TIMELINE");
            let show = ask.take("ADD");
            let shown = ask.take("WHEREBEAT");
            ask.skip(&["MUSIC", "ALL", "ONLYSHOW"]);
            shown || beat && (mark || (timeline && show))
        }
        "background" => background(ask, project),
        "fill_frame" => {
            ask.take("MAKE");
            ask.take("FILLFRAME") || ask.pull(|s| matches!(s, Slot::Area("full"))).is_some()
        }
        "fill_sides" => sides(ask, reader),
        "remove" => remove(reader, ask),
        "change_text" => change_text(reader, ask),
        "move" => shift(reader, ask, this),
        "resize" => resize(reader, ask, this),
        _ => return None,
    };
    Some(if fits { ask.done() } else { None })
}

/// "Hide Maria Santos and Syra Velasco." Read the names before a title, a place or a time
/// can take part of one. Anything other than a name or a whole quoted text needs its own verb.
pub(super) fn hide_text(project: &Project, words: &[Lexeme]) -> Option<Inputs> {
    use super::understand::{Known, as_typed, known};
    use super::words::SCREEN_TEXT;

    let polite = |w: &Lexeme| matches!(w.word.as_str(), "please" | "pls" | "po" | "paki");
    let mut words = words;
    while words.first().is_some_and(polite) {
        words = &words[1..];
    }
    // "Hide Maria Po" names her.
    while words
        .last()
        .is_some_and(|w| polite(w) && (w.word != "po" || w.raw == "po"))
    {
        words = &words[..words.len() - 1];
    }
    if let [first, second, rest @ ..] = words
        && matches!(first.word.as_str(), "can" | "could" | "would")
        && second.word == "you"
    {
        words = rest;
    }
    let what = |group: &str| Inputs::from([("what".into(), group.into())]);
    let first = words.first()?.word.as_str();
    // "Show the names again", "remove the blur from the links": only these, and nothing else that is
    // private.
    if matches!(first, "show" | "ipakita" | "unblur" | "remove") {
        // As typed: "links" looks like a slip of a word with another meaning.
        let typed: Vec<String> = words[1..].iter().map(|w| w.raw.to_lowercase()).collect();
        let mut said: Vec<&str> = typed.iter().map(String::as_str).collect();
        let blur = said
            .iter()
            .position(|w| *w == "blur")
            .filter(|_| first == "remove");
        if let Some(at) = blur {
            said.drain(..=at);
        } else if first == "remove" {
            return None;
        }
        let before = said.len();
        said.retain(|w| !["again", "ulit"].contains(w));
        let again = said.len() < before || first != "show" && first != "ipakita";
        said.retain(|w| {
            ![
                "the", "all", "from", "sa", "yung", "ung", "ang", "mga", "mo",
            ]
            .contains(w)
        });
        let said = said.join(" ");
        let (group, _) = (SCREEN_TEXT.iter()).find(|(_, phrases)| {
            phrases
                .iter()
                .any(|phrase| phrase.eq_ignore_ascii_case(&said))
        })?;
        let hidden = project.hidden.as_ref();
        let known = hidden.is_some_and(|hidden| hidden.what.iter().any(|what| what == group));
        return (again || known).then(|| {
            let mut inputs = what("nothing");
            inputs.insert("text".into(), (*group).into());
            inputs
        });
    }
    if !matches!(
        first,
        "hide" | "blur" | "cover" | "censor" | "takpan" | "itago" | "i" | "palabuin"
    ) {
        return None;
    }
    let (Known::Meaning("HIDE"), used) = known(words) else {
        return None;
    };
    // Who types "hide" small means the capitals that follow.
    let meant = !words[0].raw.starts_with(char::is_uppercase);
    words = &words[used..];
    let article = |w: &Lexeme| {
        matches!(
            w.word.as_str(),
            "mo" | "po" | "yung" | "ung" | "ang" | "the" | "all" | "mga"
        )
    };
    while words.first().is_some_and(article) {
        words = &words[1..];
    }
    for suffix in ["on the screen", "on screen", "sa screen"] {
        let n = suffix.split(' ').count();
        if words.len() > n
            && words[words.len() - n..]
                .iter()
                .map(|w| w.word.as_str())
                .eq(suffix.split(' '))
        {
            words = &words[..words.len() - n];
            break;
        }
    }
    if !words.iter().any(|w| w.quoted) {
        let target = |phrase: &str| {
            let mut parts = phrase.split(' ');
            words.iter().all(|w| {
                parts
                    .next()
                    .is_some_and(|part| w.raw.eq_ignore_ascii_case(part))
            }) && parts.next().is_none()
        };
        if target("presenter's name") {
            return super::text::written(project)
                .next()
                .is_none()
                .then(|| what("names"));
        }
        for (group, phrases) in SCREEN_TEXT {
            if phrases.iter().any(|phrase| target(phrase)) {
                return Some(what(group));
            }
        }
    }
    if words.first().is_some_and(|w| {
        matches!(
            w.word.as_str(),
            "name" | "names" | "word" | "words" | "text" | "pangalan" | "si"
        )
    }) {
        words = &words[1..];
    }
    let mut texts = Vec::new();
    for part in words.split(|w| matches!(w.word.as_str(), "and" | "at" | "," | "&")) {
        let text = match part {
            [one] if one.quoted => one.raw.clone(),
            // "Angela" and "RJV" alone are names, and "Captions" is not.
            [one]
                if !one.raw.contains(char::is_numeric)
                    && (crate::hide::first_name(&one.raw) || crate::hide::initials(&one.raw)) =>
            {
                as_typed(part, 0..1)
            }
            // "Zyra", which is no slip of another word
            [one]
                if meant
                    && one.raw.starts_with(char::is_uppercase)
                    && one.raw.chars().count() > 2
                    && one.raw.chars().all(char::is_alphabetic)
                    && one.word == one.raw.to_lowercase()
                    && known(part).0 == Known::Nothing =>
            {
                as_typed(part, 0..1)
            }
            [_, _, ..] if part.len() <= 6 && full_name(part, meant) => {
                as_typed(part, 0..part.len())
            }
            _ => return None,
        };
        if text.is_empty()
            || text.contains([',', ';', '\n'])
            || crate::hide::GROUPS.contains(&text.as_str())
        {
            return None;
        }
        texts.push(text);
    }
    Some(Inputs::from([("text".into(), texts.join(", "))]))
}

/// Whether these words are written like a name: "Maria dela Cruz", "J.R. Velasco". A request in
/// capitals is none: in "Hide My Captions" every word says something. `meant`: only names are in
/// capitals in it.
fn full_name(words: &[Lexeme], meant: bool) -> bool {
    use super::understand::{Known, known};
    let like = |w: &Lexeme| {
        let sign = |c: char| c.is_alphabetic() || ".-'".contains(c);
        !w.quoted && w.raw.starts_with(char::is_uppercase) && w.raw.chars().all(sign)
    };
    // As typed: "Frenzo" is no slip of a word.
    let says = |w: &Lexeme| {
        let word = w.raw.to_lowercase();
        known(&[Lexeme { word, ..w.clone() }]).0
    };
    let small = |w: &Lexeme| crate::hide::inside_name(&w.raw);
    let [first, rest @ .., last] = words else {
        return false;
    };
    let names = || words.iter().filter(|w| !small(w));
    // "Maria Go" and "JM R" end with what is a small word elsewhere, and "May Santos" begins so.
    let begins = says(first) != Known::Small
        || crate::hide::first_name(&first.raw)
        || first.raw.chars().count() == 1
        || meant && says(last) == Known::Nothing;
    like(first)
        && like(last)
        && rest.iter().all(|w| small(w) || like(w))
        && names().count() <= 4
        && begins
        && names().any(|w| {
            says(w) == Known::Nothing
                || crate::hide::first_name(&w.raw)
                || crate::hide::initials(&w.raw)
        })
}

/// The words and pictures on the video, as people call them and as `remove`, `move` and
/// `change_text` do.
const TEXTS: Names = &[
    ("TITLE", "title"),
    ("HOOK", "hook"),
    ("NAMETAG", "name_tag"),
    ("ENDCARD", "end_card"),
];
const LAID: Names = &[
    ("STICKER", "sticker"),
    ("PICTURE", "picture"),
    ("BROLL", "picture"),
];

/// Which of them is named.
fn thing(ask: &mut Ask) -> Option<&'static str> {
    if let Some(what) = ask.named(TEXTS) {
        ask.take("TEXT");
        return Some(what);
    }
    if ask.take("TEXT") {
        return Some("text");
    }
    let what = ask.named(LAID)?;
    ask.skip(&["PICTURE", "clip"]);
    Some(what)
}

/// Which of several is meant, into `which` and `at`.
fn which(reader: &Reader, ask: &mut Ask) {
    if ask.take("ALL") {
        ask.set("which", "all".into());
    } else if ask.take("ONLYFIRST") | ask.take("ATSTART") | ask.take("START") {
        ask.set("which", "first".into());
    } else if ask.take("ONLYLAST") | ask.take("ATEND") | ask.take("END") {
        ask.set("which", "last".into());
    }
    match ask.pull(|s| matches!(s, Slot::At(_) | Slot::Here)) {
        Some(Slot::At(t)) => ask.set("at", time(t)),
        Some(_) => ask.set("at", time(reader.scene.at)),
        None => {}
    }
}

/// Takes the name of a sticker, or the words of a text, into `name`.
fn called(ask: &mut Ask) {
    match ask.pull(|s| matches!(s, Slot::Sticker(_) | Slot::Quote(_) | Slot::Written(_))) {
        Some(Slot::Sticker(name)) => ask.set("name", name.into()),
        Some(Slot::Quote(words) | Slot::Written(words)) => ask.set("name", words),
        _ => {}
    }
}

fn remove(reader: &Reader, ask: &mut Ask) -> bool {
    let project = reader.scene.project;
    let one_zoom = |ask: &mut Ask| {
        if let Some(Slot::At(t)) = ask.pull(|s| matches!(s, Slot::At(_))) {
            ask.set("at", time(t));
        }
    };
    if ask.take("NOZOOM") {
        ask.skip(&["FACE", "ONFACE", "ALL", "EFFECT"]);
        ask.set("what", "zooms".into());
        one_zoom(ask);
        return true;
    }
    // "Hide the title" takes it off. "Hide my name" covers a spot on the picture, and "hide his face
    // with an emoji" wants one more.
    let hides = ["TITLE", "HOOK", "ENDCARD", "STICKER"];
    let sticker = ask.slots.iter().any(|s| matches!(s, Slot::Sticker(_)));
    let hides = !ask.has("REMOVE") && !sticker && hides.iter().any(|m| ask.has(m));
    if !(ask.take("REMOVE") || hides && ask.take("HIDE")) {
        return false;
    }
    let bars = ask.has("BARS") && super::picture::has_bars(project);
    let plain: Names = match bars {
        true => &[("BARS", "bars")],
        false => &[("ZOOM", "zooms"), ("SOUND", "sounds"), ("HIDE", "blur")],
    };
    if let Some(what) = ask.named(plain) {
        ask.set("what", what.into());
        ask.skip(&["ALL", "EFFECT", "SIDE", "ONFACE", "FACE"]);
        if bars {
            // "The black bars at the top and bottom"
            while ask
                .pull(|s| matches!(s, Slot::Area("top" | "bottom")))
                .is_some()
            {}
        }
        if what == "zooms" {
            one_zoom(ask);
        }
        return true;
    }
    // "Remove the second line" of a video in which nobody speaks: one of its texts.
    if let Some(Slot::Line(nth)) = ask.pull(|s| matches!(s, Slot::Line(_))) {
        let lines = super::added::named(project, "text");
        let nth = nth.checked_sub(1).unwrap_or(lines.len().wrapping_sub(1));
        let Some(line) = lines.get(nth).filter(|_| reader.said().is_none()) else {
            return false;
        };
        if let ItemBody::Text(text) = &line.body {
            ask.set("name", text.text.clone());
        }
        ask.set("what", "text".into());
        ask.set("at", time(line.start));
        return true;
    }
    // "Remove earth.jpg", "remove the fire sticker", 'remove the title "Day 1"'
    let picture = |s: &Slot| matches!(s, Slot::File(_, AssetKind::Image | AssetKind::Video));
    let file = ask.pull(picture);
    let mut what = thing(ask);
    let at = match file {
        Some(Slot::File(file, _)) => {
            let pictures = super::added::named(project, "picture");
            let shows = |i: &&&crate::project::Item| i.clip().is_some_and(|c| c.asset == file);
            let Some(item) = pictures.iter().find(shows) else {
                return false;
            };
            what = Some("picture");
            Some(item.start)
        }
        _ => None,
    };
    let Some(what) = what else { return false };
    called(ask);
    which(reader, ask);
    if let Some(at) = at {
        ask.set("at", time(at));
    }
    // "Remove the text" could be the captions as well.
    let which = ["which", "at", "name"]
        .iter()
        .any(|id| ask.inputs.contains_key(*id));
    if what == "text" && !which && super::captions::shown(project) {
        return false;
    }
    ask.set("what", what.into());
    true
}

fn change_text(reader: &Reader, ask: &mut Ask) -> bool {
    if !ask.take("REWRITE") {
        return false;
    }
    ask.skip(&["MAKE", "TO"]);
    ask.skip(super::words::REWRITES);
    let mut texts = Vec::new();
    while let Some(Slot::Quote(text) | Slot::Written(text)) =
        ask.pull(|s| matches!(s, Slot::Quote(_) | Slot::Written(_)))
    {
        texts.push(text);
    }
    let captions = ask.take("CAPTION") | ask.take("LYRIC");
    // "The first line"
    let line = match ask.pull(|s| matches!(s, Slot::Line(_))) {
        Some(Slot::Line(1)) => {
            ask.set("which", "first".into());
            true
        }
        Some(Slot::Line(0)) => {
            ask.set("which", "last".into());
            true
        }
        Some(Slot::Line(nth)) => {
            let lines = super::added::named(reader.scene.project, "text");
            let Some(line) = lines.get(nth - 1) else {
                return false;
            };
            ask.set("at", time(line.start));
            true
        }
        _ => ask.take("line") | ask.take("linya"),
    };
    let line = line.then_some("text");
    let what = match captions {
        true => Some("captions"),
        false => thing(ask)
            .filter(|what| !["sticker", "picture"].contains(what))
            .or(line),
    };
    let (Some(what), Some(new)) = (what, texts.pop()) else {
        return false;
    };
    which(reader, ask);
    // Which of all the captions?
    if captions && !ask.inputs.contains_key("at") {
        return false;
    }
    if let Some(old) = texts.pop() {
        ask.set("name", old);
    }
    ask.set("what", what.into());
    ask.set("text", new);
    texts.is_empty()
}

/// Where on the picture something should go, taken out of what was said with `take` and `slots`.
pub(super) fn place(
    take: &mut dyn FnMut(&str) -> bool,
    slots: &mut Vec<Slot>,
) -> Option<&'static str> {
    let sides = ["top", "bottom", "center", "left", "right"];
    let area = |s: &Slot| matches!(s, Slot::Area(area) if sides.contains(area));
    if let Some(at) = slots.iter().position(area)
        && let Slot::Area(area) = slots.remove(at)
    {
        // "Move it up to the top"
        for word in ["HIGHER", "LOWERPLACE"] {
            take(word);
        }
        return Some(if area == "center" { "middle" } else { area });
    }
    if take("MIDDLE") {
        return Some("middle");
    }
    if take("OFFFACE") {
        return Some("clear");
    }
    if take("HIGHER") {
        return Some("higher");
    }
    take("LOWERPLACE").then_some("lower")
}

fn shift(reader: &Reader, ask: &mut Ask, this: bool) -> bool {
    let Some(to) = place(&mut |word| ask.rest.remove(word), &mut ask.slots) else {
        return false;
    };
    // "Put the title at the top" could be a new one.
    let moves = ask.take("MOVE") || ["higher", "lower", "clear"].contains(&to);
    ask.skip(&["MAKE", "KEEP", "screen"]);
    let project = reader.scene.project;
    let what = thing(ask).or_else(|| {
        // "Move this up"
        let id = reader.scene.selection.first().filter(|_| this)?;
        let kinds = ["sticker", "picture", "text"];
        let has = |what: &&&str| {
            super::added::named(project, what)
                .iter()
                .any(|i| i.id == *id)
        };
        kinds.iter().find(has).copied()
    });
    let Some(what) = what.filter(|_| moves) else {
        return false;
    };
    called(ask);
    which(reader, ask);
    ask.set("what", what.into());
    ask.set("to", to.into());
    // "The text" with captions there too is read before this.
    let named = this || ask.inputs.contains_key("name");
    what != "text" || named || !super::captions::shown(project)
}

/// "Make the name tag bigger", "make the rocket smaller", "make this title bigger". All the titles
/// together are for `caption_size`.
fn resize(reader: &Reader, ask: &mut Ask, this: bool) -> bool {
    let bigger = ask.take("BIG");
    if bigger == ask.take("SMALL") || ask.has("ADD") {
        return false;
    }
    ask.set("size", if bigger { "bigger" } else { "smaller" }.into());
    ask.skip(&["MAKE", "MORE", "BIT", "SIZE"]);
    let what = thing(ask);
    called(ask);
    which(reader, ask);
    let one = ["name", "which", "at"];
    let one = one.iter().any(|id| ask.inputs.contains_key(*id));
    let Some(what) = what.filter(|_| !this) else {
        // The one that is selected
        return this && !one;
    };
    let items = super::added::named(reader.scene.project, what);
    let sized = items.iter().any(|item| super::chosen::has_size(item));
    let fits = match what {
        // All of them are for `caption_size`, and so are the captions.
        "text" => one,
        "title" => one || items.is_empty(),
        // "Make the picture bigger" may be about the video itself.
        "picture" => sized,
        _ => sized || items.is_empty(),
    };
    ask.set("what", what.into());
    fits
}

/// "Make the background blue", "stop the background from moving", "remove the circles in the
/// background". Only a video without pictures has one of its own.
fn background(ask: &mut Ask, project: &Project) -> bool {
    if project.track(SCENERY).is_none() {
        return false;
    }
    let circles = ask.take("CIRCLE") | ask.take("shapes") | ask.take("shape");
    let named = ask.take("BACKGROUND") | (circles && ask.take("MUSIC"));
    let moves = ask.take("MOVE");
    ask.skip(&["ALL"]);
    let (dark, light) = (ask.take("DARK"), ask.take("LIGHT") | ask.take("BRIGHT"));
    let color = match ask.pull(|s| matches!(s, Slot::Color(_))) {
        Some(Slot::Color(color)) => Some(color),
        // "Make the background darker"
        _ => (dark || light).then_some(project.canvas.background),
    };
    if let Some(color) = color {
        ask.skip(&["COLOR", "MAKE", "USE", "ADD", "MORE", "BIT"]);
        // "Dark green", "light blue"
        let half = |c: u8, end: u8| c / 2 + end / 2;
        let color = match (dark, light) {
            (true, _) => Color::rgb(color.r / 2, color.g / 2, color.b / 2),
            (_, true) => Color::rgb(half(color.r, 255), half(color.g, 255), half(color.b, 255)),
            _ => color,
        };
        ask.set("color", color.to_string());
        return named && !moves && !circles;
    }
    let stops = ask.take("stop") | ask.take("still");
    ask.skip(&["MAKE"]);
    if stops {
        ask.set("circles", "still".into());
        return named || circles;
    }
    ask.set("circles", "none".into());
    ask.take("REMOVE") && (circles || named)
}

fn voice_over(reader: &Reader, ask: &mut Ask, this: bool) -> bool {
    let read = ask.take("READ");
    let over = ask.take("VOICEOVER");
    let voice = ask.take("VOICE");
    let add = ask.take("ADD");
    if !(read || over || voice && add) {
        return false;
    }
    let text = match ask.pull(|s| matches!(s, Slot::Written(_) | Slot::Quote(_))) {
        Some(Slot::Written(text) | Slot::Quote(text)) => Some(text),
        // "Read this out loud" with a title selected.
        _ if this && read => {
            ask.skip(&["TITLE", "TEXT"]);
            let picked = |id: &String| match &reader.scene.project.item(id)?.body {
                ItemBody::Text(text) => Some(text.text.replace('*', "")),
                _ => None,
            };
            reader.scene.selection.iter().find_map(picked)
        }
        _ => None,
    };
    let Some(text) = text else { return false };
    ask.set("text", text);
    if let Some(Slot::Voice(name)) = ask.pull(|s| matches!(s, Slot::Voice(_))) {
        ask.set("voice", name);
    }
    ask.skip(&["MAKE", "USE", "AUDIO"]);
    match ask.pull(|s| matches!(s, Slot::At(_) | Slot::Here)) {
        Some(Slot::At(t)) => ask.set("at", time(t)),
        _ if ask.take("ATSTART") => ask.set("at", "0".into()),
        _ => {}
    }
    true
}

/// "in Harper's voice", "boses ni Hugh": the voice, and the other words.
pub(super) fn named_voice(words: &[Lexeme]) -> Option<(String, Vec<Lexeme>)> {
    let voice = |w: &Lexeme| !w.quoted && ["voice", "boses"].contains(&w.word.as_str());
    let at = words.iter().position(voice)?;
    let name = |range: std::ops::Range<usize>| -> Option<(String, std::ops::Range<usize>)> {
        let words = words.get(range.clone())?;
        if words.is_empty() || words.iter().any(|w| w.quoted) {
            return None;
        }
        let text: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
        let text = text.join(" ");
        let text = text.trim_end_matches("'s");
        // "My voice" is the person talking, unless they ask for their copy by that name.
        speak::voices()
            .into_iter()
            .find(|known| known.name.to_lowercase() == text && known.name != "My voice")
            .map(|known| (known.name, range))
    };
    let before = (1..=2).filter_map(|n| Some(at.checked_sub(n)?..at));
    let ni = words.get(at + 1).is_some_and(|w| w.word == "ni");
    let after = (1..=2).filter(|_| ni).map(|n| at + 2..at + 2 + n);
    let (name, range) = before.chain(after).find_map(name)?;
    let kept = |i: &usize| !range.contains(i) && !(ni && *i == at + 1);
    let rest = (0..words.len()).filter(kept).map(|i| words[i].clone());
    Some((name, rest.collect()))
}

fn clean_voice(ask: &mut Ask, this: bool, selected: bool) -> bool {
    let noise = ask.take("NOISE");
    let clean = ask.take("CLEANVOICE") | ask.take("DENOISE");
    let voice = ask.take("VOICE") | ask.take("AUDIO") | ask.take("SOUND");
    let clearer = ask.take("CLEARER");
    ask.skip(&["MAKE", "ADD", "LESS", "SMALL", "REMOVE", "FIX", "ALL"]);
    if noise {
        // "Remove the noise in the background when I talk", "there's too much noise"
        ask.skip(&[
            "TALKING",
            "MUTE",
            "behind",
            "BACKGROUND",
            "TOOMANY",
            "QUIETER",
        ]);
    }
    ask.strength();
    ask.clips(this, selected);
    noise || clean || (voice && clearer)
}

fn voice_effect(ask: &mut Ask, here: f64) -> bool {
    let voice = ask.take("VOICE") | ask.take("SOUND") | ask.take("AUDIO");
    let effect = ask.take("EFFECT");
    let named = ask.named(VOICES);
    if ask.take("REMOVE") || ask.take("NOEFFECT") {
        ask.set("effect", "none".into());
        return voice && (effect || named.is_some());
    }
    let Some(named) = named else { return false };
    ask.set("effect", named.into());
    let add = ask.take("ADD") | ask.take("MAKE");
    ask.skip(&["USE", "FILTER"]);
    ask.phrase();
    // An echo is one by itself; a phone or a robot may be something to look at.
    let when = ask.inputs.contains_key("phrase")
        || (ask.slots.iter()).any(|s| matches!(s, Slot::Range(..) | Slot::At(_)));
    let heard = voice || effect || (named == "echo" && (add || when));
    heard && ask.stretch(here, Some(2.0))
}

/// Takes the name of the song that plays, which then means the music.
fn playing(ask: &mut Ask, project: &Project) -> bool {
    let mut beds = super::sound::beds(project).filter_map(|item| Some(&item.clip()?.asset));
    let file = ask.slots.iter().find_map(|slot| match slot {
        Slot::File(file, AssetKind::Audio) => Some(file.clone()),
        _ => None,
    });
    let mut any = super::sound::beds(project).peekable();
    // Without music yet, the action itself says to add some first.
    let none = any.peek().is_none();
    file.is_some_and(|file| none || beds.any(|bed| *bed == file)) && {
        ask.pull(|s| matches!(s, Slot::File(_, AssetKind::Audio)))
            .is_some()
    }
}

fn volume(ask: &mut Ask, project: &Project) -> bool {
    let up = [
        ("MUSICUP", "MUSIC"),
        ("VOICEUP", "VOICE"),
        ("SOUNDSUP", "SOUND"),
    ];
    for (both, what) in up {
        if ask.take(both) {
            ask.rest.insert(what);
            ask.rest.insert("LOUDER");
        }
    }
    if playing(ask, project) {
        ask.rest.insert("MUSIC");
        if ask.take("LOWER") {
            ask.rest.insert("QUIETER");
        }
    }
    // "Lower the volume of the music"; "make the music quiet".
    let raised = ask.take("VOLUME");
    let louder = raised && ask.take("HIGHER");
    let level = raised || ask.has("VOICE") || ask.has("MUSIC");
    ask.take("bring");
    // "Mahina yung boses ko" is a complaint, "gawing mahina ang music" a wish, and so is "mahina
    // lang yung music". Of a voice that could be either.
    let only = ask.take("SOFTLY");
    if only && ask.has("VOICE") {
        return false;
    }
    let faint = ask.take("FAINT") | only;
    let wished = faint && (ask.has("MAKE") || only);
    let louder = louder | ask.take("LOUDER") | (level && ask.take("BIG")) | (faint && !wished);
    let quieter = ask.take("QUIETER") | (level && ask.take("SMALL")) | wished;
    let of = ask.named(&[
        ("MUSIC", "music"),
        ("VOICE", "voice"),
        ("SOUND", "sounds"),
        ("AUDIO", "everything"),
    ]);
    ask.skip(&["MAKE", "ALL"]);
    ask.strength();
    if louder == quieter {
        return false;
    }
    if let Some(of) = of.filter(|of| *of != "everything") {
        ask.set("of", of.into());
    }
    let change = if louder { "louder" } else { "quieter" };
    ask.set("change", change.into());
    true
}

fn mute(ask: &mut Ask, project: &Project, here: f64) -> bool {
    let on = ask.take("UNMUTE");
    let sound = ask.take("MUTESOUND");
    let off = ask.take("MUTE") | sound;
    let of = ask.named(&[
        ("MUSIC", "music"),
        ("VOICE", "voice"),
        ("SOUND", "sounds"),
        ("AUDIO", "video"),
    ]);
    // "Remove the audio" is the video's own. Music and sound effects are taken out, not muted.
    let gone = !off && !on && of == Some("video") && ask.take("REMOVE");
    if sound && of.is_none() && super::voice::effects(project).next().is_some() {
        // Which of the two sounds?
        return false;
    }
    ask.skip(&["clip"]);
    if ask.take("ALL") && (off || on) && of.is_none() {
        ask.set("of", "everything".into());
    } else if let Some(of) = of.filter(|of| *of != "video") {
        ask.set("of", of.into());
    }
    if on {
        ask.set("sound", "on".into());
    }
    (on || off || gone) && ask.stretch(here, None)
}

fn filter(ask: &mut Ask, this: bool, selected: bool) -> bool {
    let filter = ask.take("FILTER");
    let none = ask.take("NOFILTER");
    let remove = ask.take("REMOVE") | none;
    // "Black and white like an old photo", "a vintage film look": the first word says it all.
    if ask.has("BLACKWHITE") {
        ask.take("VINTAGE");
    }
    if ask.has("BLACKWHITE") || ask.has("VINTAGE") {
        ask.take("FILM");
    }
    let look = ask
        .named(LOOKS)
        .or_else(|| {
            let looks = filter || ask.has("COLOR") || ask.has("STYLE");
            looks.then(|| ask.named(TINTS)).flatten()
        })
        .or_else(|| filter.then(|| ask.named(FILTERS)).flatten());
    if ask.take("EFFECT") && look.is_none() {
        return false;
    }
    ask.skip(&["ADD", "MAKE", "USE", "STYLE", "COLOR"]);
    // "Gawing mas dramatic yung kulay"
    if look.is_some() {
        ask.take("MORE");
    }
    ask.strength();
    ask.clips(this, selected);
    if remove {
        ask.set("look", "none".into());
        return filter || none || look.is_some();
    }
    let Some(look) = look else { return false };
    ask.set("look", look.into());
    true
}

fn colors(ask: &mut Ask, this: bool, selected: bool) -> bool {
    let less = ask.take("LESS") | ask.take("SMALL");
    let change = if ask.take("CONTRAST") {
        ask.skip(&["BIG"]);
        Some(if less {
            "less_contrast"
        } else {
            "more_contrast"
        })
    } else if less {
        ask.take("VIVID").then_some("less_color")
    } else {
        ask.named(COLORS)
    };
    let Some(change) = change else { return false };
    ask.set("change", change.into());
    if change == "brighter" {
        // It opens up a dark face before anything else.
        ask.skip(&["FACE", "ONFACE"]);
    }
    // "Give it a warm look"
    ask.skip(&["MAKE", "ADD", "MORE", "COLOR", "PICTURE", "STYLE"]);
    ask.strength();
    ask.clips(this, selected);
    true
}

fn smooth_skin(ask: &mut Ask, this: bool, selected: bool) -> bool {
    let whose = ask.take("SKIN") | ask.take("FACE") | ask.take("ONFACE");
    let fits = if ask.take("PIMPLE") {
        ask.skip(&["REMOVE", "HIDE", "FIX", "TOOMANY", "ALL"]);
        true
    } else {
        if ask.take("REMOVE") | ask.take("NOEFFECT") {
            ask.set("strength", "off".into());
        }
        ask.take("RETOUCH") | (ask.take("SMOOTH") && whose)
    };
    ask.skip(&["MAKE", "ADD", "USE", "FIX", "STYLE", "EFFECT", "FILTER"]);
    let light = ["LESS", "BIT", "LIGHT", "GENTLE", "MINIMAL"].map(|word| ask.take(word));
    let light = light.contains(&true);
    if ask.take("STRONG") | ask.take("MORE") {
        ask.set("strength", "strong".into());
    } else if light {
        ask.set("strength", "light".into());
    }
    ask.clips(this, selected);
    fits
}

fn effect(ask: &mut Ask, here: f64, end: f64) -> bool {
    if ask.has("TRANSITION") || ask.has("EACHCUT") {
        return false;
    }
    let word = ask.take("EFFECT");
    let none = ask.take("NOEFFECT");
    let shake = ask.has("SHAKE");
    let named = ask.named(EFFECTS).or_else(|| {
        let other = [("MIRROR", "mirror"), ("HIDE", "blur")];
        let found = other.into_iter().find(|(m, _)| word && ask.take(m));
        found.map(|(_, name)| name)
    });
    if ask.take("REMOVE") || none {
        ask.skip(&["ALL"]);
        ask.set("effect", "none".into());
        // "Remove the shake" steadies the picture.
        let one = named.is_some() && !shake;
        return (word || none || one) && ask.stretch(here, None);
    }
    let Some(named) = named else { return false };
    ask.set("effect", named.into());
    if named == "shake" {
        ask.skip(&["PICTURE"]);
    }
    if named == "glow" {
        ask.skip(&["paligid", "around"]);
    }
    ask.skip(&[
        "ADD", "MAKE", "USE", "STYLE", "ALL", "FILTER", "screen", "camera",
    ]);
    ask.strength();
    ask.phrase();
    // "A glitch at the start" is a moment like any other.
    if ask.take("ATSTART") {
        ask.slots.push(Slot::At(0.0));
    } else if ask.take("ATEND") {
        ask.slots.push(Slot::At((end - 1.0).max(0.0)));
    }
    ask.stretch(here, Some(1.0))
}

fn transition(ask: &mut Ask, this: bool) -> bool {
    let word = ask.take("TRANSITION");
    let plain = ask.take("NOTRANSITION");
    let here = ask.take("HERECUT");
    let every = ask.take("EACHCUT") | here;
    let this = this | here;
    if plain || word && ask.take("REMOVE") {
        ask.skip(&["ALL", "MAKE", "REMOVE"]);
        ask.named(TRANSITIONS);
        ask.set("kind", "none".into());
        return true;
    }
    ask.take("SMOOTH");
    let fade = ask.has("FADE");
    let mut kind = ask.named(TRANSITIONS);
    if kind == Some("slide_left")
        && let Some(Slot::Area(to)) = ask.pull(|s| matches!(s, Slot::Area(_)))
    {
        kind = Some(match to {
            "left" => "slide_left",
            "right" => "slide_right",
            "top" => "slide_up",
            "bottom" => "slide_down",
            _ => return false,
        });
    }
    if ask.take("REMOVE") {
        ask.set("kind", "none".into());
        return kind == Some("crossfade") && !fade;
    }
    // A slide or a flash alone may be about anything; a crossfade is always between two clips.
    if !(word || kind.is_some() && every || kind == Some("crossfade") && !fade) {
        return false;
    }
    if let Some(kind) = kind {
        ask.set("kind", kind.into());
    }
    ask.skip(&["ADD", "MAKE", "USE", "ALL", "EFFECT"]);
    match ask.pull(|s| matches!(s, Slot::Here | Slot::At(_))) {
        Some(Slot::At(t)) => ask.set("at", time(t)),
        Some(_) => ask.set("cuts", "here".into()),
        None if this => ask.set("cuts", "here".into()),
        None => {}
    }
    true
}

fn crop(ask: &mut Ask, this: bool, selected: bool) -> bool {
    let show = ask.take("ONLYSHOW") | ask.take("ONLY");
    let alone = ask.take("JUSTFACE");
    let crop = ask.take("CROP");
    if !(crop || show || alone || ask.has("CLOSER")) {
        return false;
    }
    if alone || ask.has("CLOSER") {
        // "Zoom in so it's just my face" is no zoom that comes and goes.
        ask.take("ZOOM");
    }
    let part = if crop && ask.take("REMOVE") {
        Some("whole")
    } else if let Some(Slot::Half(half)) = ask.pull(|s| matches!(s, Slot::Half(_))) {
        Some(half)
    } else if ask.take("FACE") | ask.take("ONFACE") | alone {
        ask.skip(&["CLOSER"]);
        Some("face")
    } else if ask.take("CLOSER") | ask.take("TIGHT") {
        Some("closer")
    } else {
        None
    };
    let Some(part) = part else { return false };
    ask.set("part", part.into());
    ask.skip(&["MAKE", "BIT", "PICTURE"]);
    ask.clips(this, selected);
    true
}

fn corner(ask: &mut Ask) -> bool {
    let inset = ask.take("PIP");
    let mut somewhere = ask.take("CORNER");
    let corner = |s: &Slot| matches!(s, Slot::Area(area) if CORNERS.contains(area));
    if let Some(Slot::Area(area)) = ask.pull(corner) {
        ask.set("corner", area.into());
        somewhere = true;
    } else if somewhere && let Some(Slot::Area(area)) = ask.pull(|s| matches!(s, Slot::Area(_))) {
        // "The top corner" is one of two.
        let corner = match area {
            "top" => "top_right",
            "left" => "bottom_left",
            "bottom" | "right" => "bottom_right",
            _ => return false,
        };
        ask.set("corner", corner.into());
    }
    if ask.take("SMALL") {
        ask.set("size", "small".into());
    } else if ask.take("BIG") {
        ask.set("size", "big".into());
    }
    ask.skip(&[
        "ADD", "MAKE", "USE", "PICTURE", "BROLL", "clip", "TALKING", "ALL", "play",
    ]);
    ask.phrase();
    ask.start();
    (inset || somewhere) && ask.file(|kind| kind != AssetKind::Audio)
}

fn sides(ask: &mut Ask, reader: &Reader) -> bool {
    // "Behind the video" is also said of music.
    let behind = ask.has("UNDER") && ask.file(|kind| kind == AssetKind::Image);
    if behind {
        ask.take("UNDER");
    }
    let bars = ask.take("BARS");
    let sides = ask.take("SIDE") | bars;
    // "Without cropping", "show the whole pictures"
    let whole = !sides && !behind && ask.take("WHOLE");
    if !(sides || behind || whole) {
        return false;
    }
    let fill = ask.take("FILL");
    // "The black bars at the top and bottom"
    let edge = |s: &Slot| matches!(s, Slot::Area("top" | "bottom" | "left" | "right"));
    while ask.pull(edge).is_some() {}
    // "Remove the black bars" where the picture leaves them: something else has to go there.
    if bars && ask.take("REMOVE") {
        let project = reader.scene.project;
        return !super::picture::has_bars(project) && super::frame::open_sides(project);
    }
    // "For vertical", where it is vertical already.
    let shape = ask.pull(|s| matches!(s, Slot::Shape(_)));
    if shape.is_some_and(|shape| ask.has("MAKE") || !reader.has_shape(&shape)) {
        return false;
    }
    if whole {
        ask.skip(&["PICTURE", "ADD", "MAKE", "ALL", "FILL", "CROPOUT"]);
        return true;
    }
    // "The black on the sides, make it white"
    let colors = |ask: &Ask| {
        ask.slots
            .iter()
            .filter(|s| matches!(s, Slot::Color(_)))
            .count()
    };
    if colors(ask) > 1 || colors(ask) == 1 && ask.has("HIDE") {
        let black = |c: Color| super::understand::color_name(c) == "black";
        ask.pull(|s| matches!(s, Slot::Color(c) if black(*c)));
    }
    ask.skip(&[
        "MAKE",
        "ADD",
        "USE",
        "PICTURE",
        "COLOR",
        "background",
        "where",
    ]);
    if behind || ask.file(|kind| kind == AssetKind::Image) {
        ask.set("fill", "picture".into());
    } else if let Some(Slot::Color(color)) = ask.pull(|s| matches!(s, Slot::Color(_))) {
        ask.set("fill", "color".into());
        ask.set("color", color.to_string());
    } else if ask.take("HIDE") {
        ask.set("fill", "blur".into());
    } else {
        return fill;
    }
    true
}
