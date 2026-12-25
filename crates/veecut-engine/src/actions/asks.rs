//! What a request asks of the clip, colour, picture and sound actions. As strict as the rest of
//! [`super::understand`]: a word none of them has a place for sends the request to an agent.

use super::Inputs;
use super::understand::{Ask, Lexeme, Reader, Slot};
use crate::project::{AssetKind, Color, ItemBody, Project};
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
fn time(t: f64) -> String {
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
        let soft = self.take("BIT") | self.take("LIGHT") | self.take("MINIMAL");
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
                ask.set("format", format.into());
            }
            (save && sound) || format.is_some() && (save || sound || only)
        }
        "filter" => filter(ask, this, selected),
        "colors" => colors(ask, this, selected),
        "smooth_skin" => smooth_skin(ask, this, selected),
        "effect" => effect(ask, scene.at),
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
            let holds = ask.take("FREEZE") | pause;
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
        "beat_marks" => {
            let beat = ask.take("BEAT");
            let mark = ask.take("MARK");
            let timeline = ask.take("TIMELINE");
            let show = ask.take("ADD");
            let shown = ask.take("WHEREBEAT");
            ask.skip(&["MUSIC", "ALL", "ONLYSHOW"]);
            shown || beat && (mark || (timeline && show))
        }
        "fill_sides" => sides(ask, reader),
        _ => return None,
    };
    Some(if fits { ask.done() } else { None })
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
    let heard = voice || effect || (named == "echo" && add);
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
    }
    // "Lower the volume of the music"; "make the music quiet".
    let level = ask.take("VOLUME");
    let level = level || ask.has("VOICE") || ask.has("MUSIC");
    let louder = ask.take("LOUDER") | (level && ask.take("BIG"));
    let quieter = ask.take("QUIETER") | (level && ask.take("SMALL"));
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
    if ask.take("ALL") && off && of.is_none() {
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
    ask.skip(&["MAKE", "ADD", "MORE", "COLOR", "PICTURE"]);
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
    let light = ask.take("LESS") | ask.take("BIT") | ask.take("LIGHT") | ask.take("MINIMAL");
    if ask.take("STRONG") | ask.take("MORE") {
        ask.set("strength", "strong".into());
    } else if light {
        ask.set("strength", "light".into());
    }
    ask.clips(this, selected);
    fits
}

fn effect(ask: &mut Ask, here: f64) -> bool {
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
    let kind = ask.named(TRANSITIONS);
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
    if !(ask.take("CROP") || show || alone || ask.has("CLOSER")) {
        return false;
    }
    if alone || ask.has("CLOSER") {
        // "Zoom in so it's just my face" is no zoom that comes and goes.
        ask.take("ZOOM");
    }
    let part = if ask.take("REMOVE") {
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
    let behind = ask.has("DUCK") && ask.file(|kind| kind == AssetKind::Image);
    if behind {
        ask.take("DUCK");
    }
    let sides = ask.take("SIDE") | ask.take("BARS");
    if !(sides || behind) {
        return false;
    }
    let fill = ask.take("FILL");
    // "The black bars at the top and bottom"
    let edge = |s: &Slot| matches!(s, Slot::Area("top" | "bottom" | "left" | "right"));
    while ask.pull(edge).is_some() {}
    // "For vertical", where it is vertical already.
    let shape = ask.pull(|s| matches!(s, Slot::Shape(_)));
    if shape.is_some_and(|shape| ask.has("MAKE") || !reader.has_shape(&shape)) {
        return false;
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
