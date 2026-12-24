//! The words `understand` knows, English and Taglish. A new way to say something is one more string
//! in its row. Words are compared without their endings, so "pauses" and "pausing" need no entry.

use crate::project::Color;

/// A meaning and the ways people write it. Longer forms win over shorter ones.
#[rustfmt::skip]
pub(super) const MEANINGS: &[(&str, &[&str])] = &[
    ("REMOVE", &[
        "remove", "cut", "cut out", "delete", "take out", "take off", "take away", "get rid of",
        "trim", "trim out", "erase", "drop", "clear", "kill", "eliminate", "clean out", "edit out",
        "tanggalin", "tanggalan", "tanggal", "alisin", "alisan", "alis", "burahin", "putulin",
        "gupitin", "bawasan", "kaltasin", "no more", "snip", "scrap", "ditch", "lose",
        "ayoko na ng", "ayaw ko na ng", "take them out", "take it out", "clean up",
    ]),
    ("ADD", &[
        "add", "ad", "put", "insert", "include", "give", "place", "show", "display", "add in",
        "put in", "throw in", "drop in", "pop in", "pop up", "pop", "pops in", "lagyan",
        "magdagdag", "dagdag", "dagdagan", "ilagay", "maglagay", "lagay", "ipakita", "pakita",
    ]),
    ("MAKE", &[
        "make", "turn", "turn into", "change", "convert", "switch", "set", "gawin", "gawing",
        "palitan", "transform",
    ]),
    ("USE", &["use", "apply", "try", "gamitin", "gamitan"]),
    ("ENDWITH", &["end with", "finish with", "close with", "end it with", "tapusin sa"]),
    ("PAUSE", &[
        "pause", "silence", "silent part", "silent bit", "silent moment", "quiet part", "quiet bit",
        "quiet moment", "dead air", "dead space", "dead spot", "gap", "awkward pause",
        "awkward silence", "long pause", "long silence", "empty part", "blank part",
        "patay na oras", "patay na hangin", "tahimik", "tahimik na parte", "tahimik na part",
        "katahimikan", "mahabang pause", "mahahabang pause", "long gap", "mahabang tahimik",
        "awkward gap", "breathing room", "waiting part", "waiting", "loading part",
        "loading screen", "patlang",
        "patlang na walang nagsasalita", "part na walang nagsasalita", "empty space",
    ]),
    ("TIGHT", &[
        "tight", "tighter", "tighten", "tighten up", "snappy", "snappier", "fast paced",
        "faster paced", "faster pace", "jump cut", "sikipan", "higpitan",
    ]),
    ("PUNCHY", &["punchy", "punchier", "more punchy", "more energetic"]),
    ("RETAKE", &[
        "retake", "repeat", "repeated take", "repeated line", "repeated part", "double take",
        "bad take", "mistake", "false start", "repetition", "paulit ulit", "pagkakamali",
        "thing i said twice", "line i said twice", "part i said twice", "what i said twice",
        "line i repeated", "part i repeated", "thing i repeated", "what i repeated",
        "repeated sentence", "duplicate line", "extra take", "mga ulit", "ulit na linya",
        "mga ulit na linya", "inulit ko", "inulit kong linya", "inulit na linya", "nadobleng linya",
        "nadoble", "blooper", "flub", "stuff i said twice", "mali", "mali ko", "mga mali ko",
        "stumble", "part where i stumble", "where i stumble", "say um", "word i repeated",
    ]),
    ("FILLER", &[
        "um", "ums", "umm", "umms", "uhm", "uhms", "uh", "uhs", "uhh", "ah", "ahs", "ahh", "ahhs",
        "erm", "filler", "filler word", "stutter", "um and uh", "ums and uhs", "ums and ahs",
        "uhs and ums",
    ]),
    ("CAPTION", &[
        "caption", "subtitle", "sub", "caption it", "closed caption", "auto caption",
        "auto subtitle", "cc", "captionan", "i caption",
    ]),
    ("BIG", &[
        "big", "bigger", "large", "larger", "enlarge", "huge", "lakihan", "palakihin", "malaki",
        "mas malaki", "increase", "size up", "scale up", "too small", "ang liit", "sobrang liit",
        "masyadong maliit", "can't read", "cant read", "hindi mabasa", "di mabasa",
    ]),
    ("SMALL", &[
        "small", "smaller", "tiny", "shrink", "reduce", "decrease", "liitan", "paliitin", "maliit",
        "mas maliit", "size down", "scale down", "too big", "ang laki", "sobrang laki",
        "masyadong malaki",
    ]),
    ("SIZE", &["size", "font size", "text size"]),
    ("WORDPOP", &[
        "one word at a time", "word by word", "single word", "bold pop", "tiktok", "tiktok style",
        "bold", "popping", "hormozi", "hormozi style", "chunky", "thick", "one by one",
        "pop in one by one", "pop in as i say them", "pop up as i say them", "pop in as i talk",
        "isa isa", "isa isang lumalabas",
    ]),
    ("CLEAN", &["clean", "simple", "plain", "malinis"]),
    ("KARAOKE", &[
        "karaoke", "karaoke style", "sing along", "highlighted word", "light up as i say them",
        "light up as i speak", "light up as i talk", "highlight as i say them",
        "highlight each word", "highlight the word", "highlight every word",
        "light up word by word", "light up one by one",
    ]),
    ("FONT", &["font", "typeface", "font style"]),
    ("COLOR", &["color", "colour", "kulay"]),
    ("TEXT", &["text", "word", "letter"]),
    ("MINIMAL", &["minimal", "minimalist", "subtle", "nothing fancy"]),
    ("SUBTITLESTYLE", &[
        "subtitle style", "movie subtitle", "netflix style", "netflix", "like a movie subtitle",
        "like movie subtitle", "normal subtitle", "regular subtitle",
    ]),
    ("MUSIC", &[
        "music", "song", "bgm", "background music", "background song", "soundtrack", "music bed",
        "background track", "tugtog", "musika", "kanta", "as background", "as the background",
        "bilang background", "as background music", "bilang background music", "in the background",
    ]),
    ("CALM", &["calm", "chill", "chill out", "soft", "relaxing", "lofi", "lo fi", "quiet"]),
    ("DUCK", &[
        "under my voice", "under the voice", "behind my voice", "ducked", "duck",
        "quieter when i talk", "quiet when i talk", "lower when i talk", "low when i talk",
        "quieter when i speak", "lower when i speak", "that ducks when i talk",
        "that ducks under my voice", "that goes down when i talk", "that gets quiet when i talk",
        "that gets quieter when i talk", "that dips when i talk", "that dips when i speak",
        "hihina pag nagsasalita ako", "na hihina kapag nagsasalita ako",
        "na humihina pag nagsasalita ako", "low volume", "underneath", "behind it",
        "behind the whole thing", "behind the video", "behind the whole video", "under it",
        "under the video", "under the whole video", "under everything", "in the back",
    ]),
    ("TALKING", &[
        "while i talk", "when i talk", "as i talk", "while i'm talking", "while im talking",
        "while i speak", "when i speak", "as i speak", "habang nagsasalita ako",
        "pag nagsasalita ako", "kapag nagsasalita ako", "now and then", "every now and then",
        "from time to time", "once in a while", "while talking", "when talking",
        "habang nagsasalita",
    ]),
    ("ONTEXT", &[
        "when the title appears", "when the title shows up", "when the title pops up",
        "when text appears", "when the text appears", "when text pops up", "when the text pops up",
        "when the picture appears", "when the photo appears", "on the text", "on text",
        "on the title", "on the titles", "when the title shows", "when text shows up",
        "when the text shows up",
    ]),
    ("ONFACE", &["on me", "on my face", "sa mukha ko", "sa akin"]),
    // Asides that change nothing about what to do.
    ("ASIDE", &[
        "between sentences", "between words", "in between", "between my sentences",
        "between the words", "before i post", "before i post it", "before posting",
        "bago ko i post", "bago i post", "would be nice", "would be fun", "would be cool",
        "would be great", "sana", "if you can", "if possible", "kung pwede", "kung kaya", "ha",
        "somewhere", "kahit saan", "theme", "them", "a little something", "on screen",
        "on the screen", "sa screen", "on my phone", "sa phone", "sa phone ko", "may konting",
        "too many", "so many", "there are too many", "ang daming", "ang dami", "over some part",
        "over some parts", "before export", "before i export", "before exporting", "way",
        "i don't like it", "i dont like it", "the whole time", "all the time", "when i move",
        "when i move around", "while i move", "kahit gumagalaw ako", "kahit gumalaw ako", "so bad",
        "can't see my face", "cant see my face", "can't see me", "cant see me",
        "di makita ang mukha ko", "di makita mukha ko", "can't hear myself", "cant hear myself",
        "ang pangit", "ang panget", "looks ugly", "for me", "to be honest", "tbh",
        "kahit konti lang", "if that's ok",
    ]),
    ("PLATFORM", &[
        "for facebook", "for fb", "for fb post", "for a fb post", "for instagram", "for ig",
        "for an ig post", "for my feed", "para sa fb", "para sa facebook", "para sa ig",
        "for my ig feed", "for ig feed", "for my ig", "for my fb", "for my page", "for my fb page",
        "for facebook page", "for my facebook page", "for my channel", "pang instagram", "pang ig",
        "pang facebook", "pang fb", "pang feed",
    ]),
    ("SOUND", &[
        "sound effect", "sfx", "sound", "sound fx", "whoosh", "swoosh", "pop sound", "click sound",
        "tunog", "whoosh sound", "whooshes and pops", "pops and whooshes", "pops and clicks",
        "clicks and pops",
    ]),
    ("HOOK", &[
        "hook", "opening line", "opening hook", "hook text", "opening text", "strong opening",
        "strong intro", "catchy opening", "catchy intro", "attention grabber", "catchy start",
        "strong start",
    ]),
    ("TITLE", &[
        "title", "title it", "headline", "heading", "text overlay", "on screen text", "title card",
        "pamagat",
    ]),
    ("NAMETAG", &[
        "name tag", "nametag", "lower third", "lowerthird", "name title", "name card", "name plate",
        "name label", "my name", "who i am", "who is talking", "who's talking", "name",
        "pangalan ko", "pangalan",
    ]),
    ("ENDCARD", &[
        "end card", "endcard", "end screen", "endscreen", "ending card", "closing card", "outro",
        "outro card", "cta", "call to action", "outro text", "follow me", "follow for more",
        "follow me for more", "follow me screen", "follow me for more screen", "subscribe screen",
        "thanks for watching", "subscribe button",
    ]),
    ("ATEND", &["at the end", "in the end", "to the end", "sa dulo", "sa huli", "sa end"]),
    ("ATSTART", &[
        "at the start", "at the beginning", "to the start", "to the beginning", "sa simula",
        "sa umpisa",
    ]),
    ("PICTURE", &["picture", "photo", "image", "pic", "litrato", "larawan", "screenshot"]),
    ("BROLL", &[
        "b roll", "broll", "cutaway", "b roll shot", "b roll footage", "b roll clip", "footage",
        "overlay footage", "extra footage",
    ]),
    ("ZOOM", &[
        "punch in", "punchin", "punch zoom", "zoom", "zoom in", "zoom cut", "jump zoom",
        "auto zoom", "zoom effect", "zoom ins", "punch ins",
    ]),
    ("SLOW", &[
        "slow", "slower", "slow down", "slow it down", "slow this down", "slow motion", "slow mo",
        "slowmo", "in slow motion", "in slow mo", "bagalan", "pabagalin", "mabagal", "mas mabagal",
        "slow this part down", "slow this clip down",
    ]),
    ("FAST", &[
        "fast", "faster", "speed up", "speed it up", "speed this up", "fast forward", "quicken",
        "speed through", "skip through", "rush through", "bilisan", "pabilisin", "mabilis",
        "mas mabilis", "sped up", "speed this part up", "speed this clip up",
    ]),
    ("SPEED", &["speed", "playback speed"]),
    ("HIDE", &[
        "hide", "blur", "blur out", "cover", "cover up", "censor", "takpan", "itago", "i blur",
        "palabuin",
    ]),
    ("CINEMATIC", &[
        "cinematic", "cinematic look", "movie look", "film look", "like a movie",
        "look like a movie", "look like a film", "like a film", "parang movie", "parang sine",
        "look cinematic", "look more cinematic", "more cinematic", "parang pelikula", "feel like a movie", "feel like a film", "movie like",
        "filmic", "cinematic style", "cinematic effect",
    ]),
    ("STYLE", &["style", "look", "istilo", "estilo", "look pack", "itsura", "hitsura"]),
    ("SHORT", &[
        "short", "shorter", "shorten", "cut down", "trim down", "cut it down", "trim it down",
        "cut this down", "trim this down", "get it down", "bring it down", "get this down",
        "bring this down", "keep it", "too long", "masyadong mahaba", "ang haba", "condense",
        "paikliin", "iklian", "maikli", "mas maikli", "paiksiin", "iksian", "tighten down",
    ]),
    ("VERSION", &["version", "cut version", "format", "mode", "size video"]),
    ("WHOLE", &[
        "without cropping", "don't crop", "dont crop", "do not crop", "no cropping",
        "show everything", "show the whole picture", "huwag i crop", "wag i crop",
        "show all of it", "keep everything visible", "don't cut anything off",
        "dont cut anything off", "without cutting anything off", "walang putol", "buo pa rin",
    ]),
    ("BARS", &["with black bars", "with bars", "black bar", "bar", "itim na gilid"]),
    ("SIDE", &[
        "side", "border", "gilid", "mga gilid", "sa gilid", "space on the side", "empty side",
        "bakante sa gilid", "bakante", "empty space on the side",
    ]),
    ("FILL", &["fill", "fill in", "fill up", "punuin", "punan"]),
    ("STARTOVER", &[
        "start over", "start again", "from scratch", "start from scratch", "reset",
        "reset the edit", "reset everything", "undo everything", "undo all",
        "go back to the first draft", "back to the first draft", "first draft", "ulitin lahat",
        "ulitin mula simula", "ibalik sa umpisa", "ibalik sa simula", "simula ulit",
        "original edit", "back to the original", "go back to the original", "revert everything",
        "ulitin sa umpisa", "ulitin natin sa umpisa", "start fresh",
        "start ulit", "scrap everything", "scrap all my edits", "scrap my edits",
        "remove all my edits", "undo all my edits", "original back", "the original back",
        "balik sa umpisa", "balik sa simula", "balik sa dati",
    ]),
    ("CHECK", &[
        "check", "double check", "review", "is it ready", "is it good", "any problem",
        "find problem", "anything wrong", "i check", "tingnan", "silipin", "inspect", "ok na ba",
        "may problema ba", "double check it", "kung ok na", "kung ok na to", "kung okay na",
        "kung may problema", "if it's ok", "if its ok", "if it's good", "if everything is ok",
        "if there are problem", "if there are any problem", "if it has problem",
        "if my video has problem", "if my video is ok", "if anything is wrong",
        "if anything's wrong", "if something is wrong", "if something's wrong",
        "if the video is ok", "for problem", "for any problem", "for mistake", "for any mistake",
        "look it over", "look over",
    ]),
    ("ALL", &[
        "all", "every", "everywhere", "every time", "all of", "lahat", "lahat ng", "each",
        "whole video", "entire video", "full video", "whole thing", "entire thing", "buong video",
        "buong vid", "whole vid", "whole edit",
    ]),
    ("EACHCUT", &[
        "every cut", "each cut", "all cuts", "all the cuts", "on every cut", "on cuts", "on the cuts",
        "between cuts", "between the cuts", "between every cut", "between clips",
        "between the clips", "between every clip", "between each clip", "between all clips",
        "between all the clips", "in between clips", "in between the clips", "between scenes",
        "between shots", "between each one", "every clip", "each clip", "all clips",
        "all the clips", "all my clips", "bawat cut", "bawat clip", "bawat putol", "kada cut",
        "kada clip", "kada putol", "lahat ng cut", "lahat ng clip", "sa mga cut", "sa mga putol",
    ]),
    ("ONLYFIRST", &[
        "first", "unang", "una", "the first time", "the first one", "first time", "first one",
        "yung una",
    ]),
    ("ONLYLAST", &[
        "last", "huling", "huli", "the last time", "the last one", "last time", "last one",
        "yung huli",
    ]),
    ("BIT", &[
        "a bit", "a little", "a little bit", "slightly", "konti", "ng konti", "nang konti",
        "bahagya", "medyo",
    ]),
    ("MORE", &["more", "extra", "pa ng", "mas"]),
    ("LESS", &["less", "not so much", "not as much"]),
    ("STRONG", &[
        "strong", "stronger", "strongly", "heavy", "intense", "a lot", "very", "super", "extreme",
        "much", "sobra", "sobrang", "todo", "full on",
    ]),
    ("LIGHT", &["light", "slight", "gentle", "mild", "kaunting", "konting"]),
    ("SMOOTH", &["smooth", "smoother", "smoothly", "seamless", "clean cut", "swabe"]),

    // Sound.
    ("VOICE", &[
        "voice", "my voice", "boses", "boses ko", "vocals", "my talking", "speech", "my speech",
        "what i say", "what i'm saying",
    ]),
    ("VOICEOVER", &[
        "voice over", "voiceover", "voice overs", "narration", "narrator", "ai voice",
        "text to speech", "tts",
    ]),
    ("READ", &[
        "read", "read out", "read out loud", "read this out loud", "read it out loud", "read aloud",
        "out loud", "aloud", "narrate", "basahin", "pabasa", "ipabasa",
    ]),
    ("AUDIO", &["audio", "original sound", "original audio", "sound of the video", "tunog ng video"]),
    ("DETACH", &[
        "extract", "detach", "separate", "split", "split off", "unlink", "pull out", "ihiwalay",
        "hiwalay", "paghiwalayin", "pahiwalay",
    ]),
    ("FIX", &["fix", "ayusin", "paayos", "repair"]),
    ("OWNTRACK", &[
        "own track", "its own track", "separate track", "sariling track", "sarili nyang track",
        "sarili niyang track", "ibang track", "hiwalay na track", "another track",
    ]),
    ("SAVE", &["save", "export", "download", "i save", "i export", "i download", "pa download"]),
    ("NOISE", &[
        "noise", "background noise", "ingay", "ingay sa likod", "ingay sa background", "hiss",
        "hum", "static", "wind noise", "background sound", "noisy", "maingay", "ang ingay",
        "sobrang ingay", "too noisy", "wind sound", "aircon sound", "loud fan", "fan noise",
        "traffic noise", "buzz", "buzzing", "humming", "hissing", "maingay yung background",
        "ingay ng background", "ingay ng hangin", "ingay ng aircon", "ingay ng electric fan",
        "ingay sa paligid", "crackling",
    ]),
    ("DENOISE", &["denoise", "noise removal", "noise reduction", "noise cancelling", "noise cancel"]),
    ("CLEANVOICE", &[
        "clean up my voice", "clean my voice", "clean up the voice", "clean the voice",
        "clean voice", "clean up the audio", "clean the audio", "clean audio", "clean up my audio",
        "clean up the sound", "clean the sound", "linisin ang audio", "linisin ang boses",
        "linisin ang boses ko", "linisin ang tunog", "linisin yung audio", "linisin yung boses ko",
        "linisin yung tunog", "studio quality",
    ]),
    ("CLEARER", &["clear", "clearer", "crystal clear", "malinaw", "mas malinaw", "linawin"]),
    ("LOUDER", &[
        "loud", "louder", "turn up", "turn it up", "increase the volume", "volume up", "boost",
        "lakasan", "palakasin", "malakas", "mas malakas", "palakasan", "louder than the music",
        "too quiet", "can't hear", "cant hear", "can't be heard", "hard to hear", "hindi marinig",
        "di marinig", "hindi ko marinig", "di ko marinig", "ang hina", "mahina", "sobrang hina",
        "masyadong mahina", "medyo mahina",
    ]),
    ("QUIETER", &[
        "quieter", "lower", "turn down", "turn it down", "volume down", "softer", "down", "hinaan",
        "pahinaan", "pahinain", "mas mahina", "too loud", "ang lakas", "masyadong malakas",
        "sobrang lakas", "less loud", "not so loud", "medyo malakas", "malakas kasi",
        "malakas masyado", "too much", "hinahina",
    ]),
    ("MUSICUP", &["music up", "song up", "bgm up", "background music up"]),
    ("VOICEUP", &["voice up", "my voice up", "boses up"]),
    ("SOUNDSUP", &["sound effects up", "sfx up"]),
    ("VOLUME", &["volume", "sound level", "audio level"]),
    ("MUTE", &[
        "mute", "i mute", "turn off the audio", "turn the audio off", "turn off the volume",
        "without any sound", "patahimikin", "silent",
    ]),
    ("MUTESOUND", &[
        "turn off the sound", "turn the sound off", "turn off sound", "remove the sound",
        "remove sound", "take the sound out", "kill the sound", "patayin ang tunog",
        "patayin ang sound", "patayin yung sound", "patayin yung tunog", "tanggalin ang tunog",
        "tanggalin ang sound", "tanggalin yung tunog", "tanggalin yung sound", "alisin ang tunog",
        "alisin yung tunog", "alisin ang sound", "alisin yung sound", "tanggalan ng tunog",
        "tanggalan ng sound", "no sound", "walang tunog lahat",
    ]),
    ("UNMUTE", &[
        "unmute", "i unmute", "turn on the sound", "turn the sound on", "turn the sound back on",
        "turn sound on", "bring back the sound", "bring the sound back", "ibalik ang tunog",
        "ibalik yung tunog", "ibalik ang sound", "ibalik yung sound", "buksan ang tunog",
    ]),
    ("ROBOT", &["robot", "robotic", "parang robot", "like a robot"]),
    ("DEEP", &[
        "deep", "deeper", "malalim", "mas malalim", "palaliman", "lower pitch", "low pitch",
        "lower pitched", "low pitched",
    ]),
    ("HIGHVOICE", &[
        "chipmunk", "high pitched", "higher pitched", "high pitch", "higher pitch", "squeaky",
        "matinis", "helium", "like a chipmunk", "pang chipmunk", "parang chipmunk", "tinisan",
        "patinisin",
    ]),
    ("PHONECALL", &[
        "phone call", "phone", "telephone", "over the phone", "talking on the phone",
        "like a phone call", "parang nasa phone", "parang tawag", "through a phone",
        "on the phone", "parang nasa telepono", "telepono",
    ]),
    ("MEGAPHONE", &["megaphone", "loudspeaker", "bullhorn"]),
    ("RADIO", &["radio", "old radio", "walkie talkie", "parang radyo", "radyo"]),
    ("ECHO", &["echo", "echoey", "echoing", "may echo"]),
    ("CAVE", &[
        "cave", "kweba", "inside a cave", "loob ng kweba", "nasa loob ng kweba", "kuweba",
        "in a cave", "loob ng kuweba", "nasa kweba",
    ]),
    ("UNDERWATER", &["underwater", "under water", "ilalim ng tubig", "nasa ilalim ng tubig"]),
    ("PADS", &["pads", "soft pads", "ambient", "ambient pads"]),
    ("PLUCKS", &["plucks", "gentle plucks", "plucked guitar"]),
    ("LIGHTBEAT", &["light beat", "soft beat", "chill beat"]),

    // Clips and time.
    ("FREEZE", &[
        "freeze", "freeze frame", "freeze the frame", "hold the frame", "hold the picture",
        "hold the shot", "pause the picture", "pause the frame", "pause the video", "i freeze",
        "patigilin", "itigil", "ihinto", "pahinto", "i hold", "stop the frame", "pahintuin",
        "hold", "stop the picture", "stop the video", "still frame", "naka pause", "make it stop",
        "freeze the screen", "freeze the video", "freeze the picture", "freeze the clip",
        "freeze the shot",
    ]),
    ("LASTFRAME", &["last frame", "final frame", "huling frame", "ending frame"]),
    ("FIRSTFRAME", &["first frame", "opening frame", "unang frame"]),
    ("REVERSE", &[
        "reverse", "backwards", "backward", "in reverse", "play in reverse", "rewind", "paatras",
        "i reverse", "i rewind", "patalikod", "rewind effect", "rewind style", "pabalik",
        "play it backwards", "play backwards", "play the clip backwards",
        "play the video backwards",
    ]),
    ("RAMP", &[
        "speed ramp", "ramp the speed", "ramp up the speed", "ramp up", "ramp", "speed curve",
        "speed ramping", "speed it up and slow it down", "speed up and slow down",
        "slow down and speed up", "slow it down and speed it up", "bumibilis at bumabagal",
        "bumabagal at bumibilis",
    ]),
    ("VELOCITY", &["velocity", "velocity edit"]),
    ("FASTIN", &["fast in", "fast at the start", "start fast", "fast then normal"]),
    ("FASTOUT", &["fast out", "fast at the end", "end fast", "normal then fast"]),
    ("SLOWMIDDLE", &["slow middle", "slow in the middle", "fast slow fast", "bagal sa gitna"]),
    ("FASTMIDDLE", &["fast middle", "fast in the middle", "slow fast slow"]),
    ("PULSE", &["pulse", "pulsing", "pulse to the beat", "heartbeat", "bounce", "bouncing"]),
    ("STEADY", &[
        "steady", "stable", "stabilize", "stabilise", "stabilization", "shaky", "too shaky",
        "less shaky", "not shaky", "wobbly", "too wobbly", "camera shake", "alog", "maalog",
        "ang alog", "sobrang alog", "masyadong maalog", "maalog na kuha", "i stabilize",
        "i steady", "nanginginig", "magalaw", "maalog kasi", "anti shake", "take out the shake",
        "take the shake out", "smooth out the shake", "hands were shaking", "hands are shaking",
    ]),
    ("FOLLOW", &[
        "follow my face", "follow the face", "follow the action", "follow the person",
        "follow the speaker", "follow me around", "track me", "track my face", "track the face",
        "keep me in the middle", "keep me centered", "keep me in the center", "keep me in frame",
        "keep me in the frame", "keep me in the picture", "keep my face in the middle",
        "keep my face in the center", "keep my face in frame", "keep my face in the frame",
        "keep my face centered", "center me", "center my face", "i center ako", "i center mo ako",
        "sundan ako", "sundan mo ako", "sundan ang mukha ko", "sundan mo yung mukha ko",
        "sundan yung mukha ko", "auto reframe", "reframe", "igitna ako", "igitna mo ako",
        "igitna mo ko", "nasa gitna ako", "nasa gitna lagi ako", "lagi akong nasa gitna",
        "sundan yung tao", "sundan ang tao", "sundan yung person", "sundan ang galaw ko",
        "always keep me in the middle", "keep me in the shot", "keep the face in the middle",
        "keep the person in the middle", "follow the subject", "keep the subject in the middle",
        "keep the camera on me", "keep the camera on my face", "kong igitna", "akong igitna",
        "kong sundan", "akong sundan",
    ]),
    ("BEAT", &[
        "beat", "beat of the music", "beat of the song", "drum", "rhythm", "drum hit",
        "beat ng music", "beat ng kanta", "beat ng tugtog", "where the music hits",
        "where the beat hits", "where the beat drops", "pumapalo yung kanta",
    ]),
    ("CUTTOBEAT", &[
        "cut to the beat", "cut to beat", "cut it to the beat", "cut on the beat", "cut on beat",
        "cut with the beat", "cut to the music", "cut to the song", "cut to music",
        "cut with the music", "cut it to the music", "cut sa beat", "cut sa music",
        "cut sa tugtog", "putol sa beat", "putol sa tugtog", "putol sa music", "putol sa kanta",
        "cut sa kanta", "cut sa beat ng music", "cut hit the beat", "cut land on the beat",
        "cut in time with the music", "clips change on the beat", "change on the beat",
        "cut match the beat", "cut match the music",
    ]),
    ("SYNC", &[
        "sync", "sync up", "match", "match up", "align", "line up", "snap", "hit", "land on", "land",
        "isabay", "sabay", "pasabay", "itugma", "tumama", "i sync", "i match",
    ]),
    ("MARK", &["mark", "marker", "i mark", "markahan", "guhit", "tanda"]),
    ("TIMELINE", &["timeline", "on the timeline", "in the timeline", "sa timeline"]),

    // Colour and effects.
    ("FILTER", &["filter", "color filter", "color look", "color preset"]),
    ("EFFECT", &["effect", "fx", "video effect", "special effect"]),
    ("BLACKWHITE", &[
        "black and white", "black n white", "black & white", "b&w", "bw", "monochrome", "grayscale",
        "greyscale", "itim at puti", "black white",
    ]),
    ("NOIR", &["noir", "film noir"]),
    ("VINTAGE", &[
        "vintage", "retro", "old school", "old movie", "old film", "like an old movie",
        "like an old film", "look like an old movie", "look like an old film", "lumang pelikula",
        "parang lumang pelikula", "lumang movie", "parang lumang movie", "old photo", "look old",
        "makaluma", "antique", "old timey",
    ]),
    ("SUNSET", &["sunset", "like sunset"]),
    ("GOLDEN", &["golden hour", "golden", "like golden hour", "look like golden hour"]),
    ("NINETIES", &[
        "90's", "1990s", "nineties", "like the 90s", "parang 90s", "90s filter", "90s look",
        "90s style", "90s vibe", "90s effect", "90s color", "90s camera",
    ]),
    ("PASTEL", &["pastel", "soft pastel", "candy color"]),
    ("FADED", &["washed out look", "faded look", "faded color"]),
    ("FILM", &["film", "film stock", "analog", "analog film", "kodak"]),
    ("OCEAN", &["ocean", "ocean blue"]),
    ("MOODY", &["moody", "dramatic", "drama"]),
    ("NIGHT", &["night", "moonlight"]),
    ("ROSY", &["rosy", "pinkish"]),
    ("PEACH", &["peach", "peachy"]),
    ("MINT", &["mint", "minty"]),
    ("ARCTIC", &["arctic", "icy", "winter"]),
    ("FOREST", &["forest", "jungle"]),
    ("BRIGHT", &[
        "bright", "brighter", "brighten", "brighten up", "lighten", "lighten up", "lighter",
        "more light", "too dark", "so dark", "looks dark", "ang dilim", "sobrang dilim",
        "masyadong madilim", "medyo madilim", "liwanagan", "paliwanagin", "paliwanagan", "maliwanag",
        "mas maliwanag", "palinawin",
    ]),
    ("DARK", &[
        "dark", "darker", "darken", "dim", "dimmer", "too bright", "so bright", "ang liwanag",
        "sobrang liwanag", "masyadong maliwanag", "padilimin", "mas madilim", "madilim",
    ]),
    ("WARM", &["warm", "warmer", "warm up", "warm color", "warm tone", "mas mainit", "mainit"]),
    ("COOL", &[
        "cooler", "cold", "colder", "cool color", "cool tone", "bluish", "bluer", "malamig",
        "mas malamig",
    ]),
    ("VIVID", &[
        "vibrant", "vivid", "colorful", "colourful", "saturated", "saturation", "color pop",
        "colour pop", "make the color pop", "more color", "more colour", "makulay", "mas makulay",
        "patingkadin", "patingkad", "matingkad", "mas matingkad", "looks dull", "too dull",
        "looks pale", "maputla", "buhayin ang kulay", "buhayin yung kulay", "boost the color",
        "color more alive",
    ]),
    ("DULL", &[
        "less saturated", "less saturation", "desaturate", "desaturated", "less color",
        "less colour", "less colorful", "less vibrant", "too colorful", "too saturated", "muted color",
    ]),
    ("CONTRAST", &["contrast", "contrasty", "more contrasty"]),
    ("SHARP", &[
        "sharp", "sharper", "sharpen", "crisp", "crisper", "i sharpen", "sharpness", "too blurry",
        "less blurry",
    ]),
    ("VHS", &[
        "vhs", "vhs tape", "old tape", "old vhs tape", "vcr", "camcorder", "old vhs", "parang vhs",
        "like an old tape", "like an old vhs tape",
    ]),
    ("SHAKE", &[
        "shake", "shaking", "screen shake", "earthquake", "alugin", "paalugin", "yugyugin",
        "shake the screen", "shake the camera", "shake the video", "shake the picture", "shake it",
        "paalugin yung screen", "alugin yung screen", "alugin ang screen",
    ]),
    ("GLITCH", &["glitch", "glitchy", "glitch out", "rgb split", "chromatic aberration"]),
    ("GRAIN", &["grain", "film grain", "grainy"]),
    ("GLOW", &["glow", "glowing", "glowy", "dreamy", "dreamy glow"]),
    ("LEAK", &["light leak", "light leaks"]),
    ("FLICKER", &["flicker", "flickering", "flickery"]),
    ("ZOOMBLUR", &["zoom blur", "speed lines", "radial blur"]),
    ("FISHEYE", &["fisheye", "fish eye", "fisheye lens"]),
    ("MOSAIC", &["pixelate", "pixelated", "pixelation", "mosaic", "pixel", "i pixelate"]),
    ("NEON", &["neon", "neon edges"]),
    ("VIGNETTE", &["vignette", "dark corners", "dark edges", "darken the corners", "darken the edges"]),
    ("DUST", &["dust", "dusty", "scratches", "film scratches", "dust and scratches"]),
    ("SCANLINES", &["scanlines", "scan lines", "crt", "old tv", "tv lines", "parang lumang tv"]),
    ("SKETCH", &["sketch", "pencil drawing", "pencil sketch", "drawing"]),
    ("HALFTONE", &["halftone", "comic", "comic book", "comic dots", "pop art"]),
    ("POSTERIZE", &["posterize", "poster look"]),
    ("DUOTONE", &["duotone", "two tone"]),

    // From clip to clip.
    ("TRANSITION", &["transition", "scene change", "palipat lipat", "paglipat"]),
    ("NOTRANSITION", &[
        "walang transition", "no transition", "without transition", "walang mga transition",
        "just plain cuts", "plain cuts", "wala nang transition", "wala ng transition",
    ]),
    ("NOFILTER", &["no filter", "without filter", "without the filter", "walang filter"]),
    ("NOEFFECT", &["no effect", "without effect", "without the effect", "walang effect"]),
    ("CROSSFADE", &["crossfade", "cross fade", "cross dissolve", "dissolve", "fade into each other"]),
    ("FADE", &["fade", "fading", "fade in and out", "mag fade"]),
    ("FADEBLACK", &["fade to black", "dip to black", "fade through black", "fade in black"]),
    ("FADEWHITE", &["fade to white", "dip to white", "fade through white"]),
    ("SLIDE", &["slide", "sliding", "push", "i slide"]),
    ("SPIN", &["spin", "spinning", "rotate", "paikutin", "umikot"]),
    ("WHIP", &["whip", "whip pan", "swipe", "fast swipe"]),
    ("WIPE", &["wipe"]),
    ("CIRCLE", &["circle", "iris"]),
    ("FLASH", &["flash", "white flash", "camera flash"]),

    // Where the picture goes.
    ("MIRROR", &[
        "mirror", "flip", "mirror image", "i mirror", "i flip", "unflip", "unmirror", "salaminin",
    ]),
    ("SIDEWAYS", &[
        "horizontally", "left to right", "left and right", "sideways", "pakaliwa", "pakanan",
    ]),
    ("UPSIDEDOWN", &["upside down", "vertically", "flip vertically", "nakabaligtad"]),
    ("CROP", &["crop", "i crop", "crop in", "crop it"]),
    ("CROPOUT", &["crop out", "crop off", "crop away"]),
    ("FACE", &["face", "my face", "mukha", "mukha ko"]),
    ("JUSTFACE", &["just my face", "only my face", "mukha ko lang", "just the face", "face only"]),
    ("CLOSER", &[
        "closer", "close up", "closeup", "ilapit", "mas malapit", "lapit", "ilapit mo pa",
        "ang layo ko", "too far away", "too far",
    ]),
    ("ONLYSHOW", &[
        "only show", "show only", "keep only", "only keep", "just show", "just keep",
        "ipakita lang",
    ]),
    ("ONLY", &["only", "alone", "by itself", "just the audio", "just the sound"]),
    ("CORNER", &["corner", "in the corner", "in a corner", "sulok", "sa sulok", "nasa sulok"]),
    ("PIP", &["picture in picture", "pip", "corner picture", "small window", "facecam style"]),
    ("SIDEBYSIDE", &[
        "side by side", "split screen", "splitscreen", "next to each other", "beside each other",
        "magkatabi", "pagtabihin", "itabi", "duet", "duet style", "tabi kami", "magkatabi kami",
        "pagtabihin kami", "split the screen", "hatiin yung screen", "hatiin ang screen",
    ]),
];

/// The parts of a picture one half means.
#[rustfmt::skip]
pub(super) const HALVES: &[(&str, &str)] = &[
    ("left half", "left"),
    ("right half", "right"),
    ("top half", "top"),
    ("upper half", "top"),
    ("bottom half", "bottom"),
    ("lower half", "bottom"),
    ("kaliwang kalahati", "left"),
    ("kanang kalahati", "right"),
];

/// Words that carry no meaning of their own here.
#[rustfmt::skip]
pub(super) const FILLING: &[&str] = &[
    "please", "pls", "plz", "can", "could", "you", "would", "will", "i", "he", "she", "they", "i'd", "i'll", "we",
    "want", "wanna", "need", "like", "to", "the", "a", "an", "my", "our", "your", "it", "its",
    "them", "'em", "it's", "this", "these", "that", "those", "me", "us", "of", "in", "on", "with",
    "for", "from", "some", "just", "now", "again", "video", "vid", "edit", "reel", "hey", "hi",
    "ok", "okay", "so", "let's", "lets", "there", "is", "are", "be", "and", "then", "also", "too",
    "as", "into", "up", "out", "go", "have", "get", "help", "his", "her", "their", "between",
    "over", "by", "one", "do", "any", "part", "bit", "nice", "or", "frame", "fit", "needs", "thing",
    "stuff", "gonna", "gotta", "kinda", "thanks", "thank", "salamat", "&", "+", ",", ".", "veecut",
    // Tagalog
    "ang", "ng", "sa", "yung", "'yung", "iyong", "mga", "mo", "ko", "ako", "naman", "nga", "po",
    "lang", "na", "pa", "ba", "kasi", "para", "at", "ito", "'to", "pwede", "pwedeng", "puwede",
    "puwedeng", "paki", "pakiusap", "gusto", "gustong", "nito", "niyan", "yan", "'yan", "iyan",
    "natin", "siya", "tapos", "saka", "nang", "may", "akong", "kong", "din", "rin", "i", "mong",
    "tol", "boss", "lods", "bes", "nyo", "niyo", "kayo", "sana", "bang", "nung", "nong", "nitong",
    "tsaka", "tska", "tas", "pala", "muna", "nalang", "talaga", "masyado", "tayo", "kami", "ulit",
    "parang", "yun", "yon", "ung", "nun", "eh", "ha", "lagi", "nandyan", "andyan", "dyan", "diyan",
    "ganyan", "ganun", "nyang", "niyang", "aking",
    // Typed the way people talk.
    "lol", "haha", "hahaha", "hahahaha", "hehe", "thx", "ty", "tnx", "u", "r", "ur", "im", "i'm",
    "ill", "theres", "there's", "thats", "that's", "maybe", "always", "bro", "dude", "guys",
];

/// Small words that may stand inside a longer form: "ibalik mo na lang sa umpisa".
#[rustfmt::skip]
pub(super) const PARTICLES: &[&str] = &[
    "mo", "na", "lang", "nalang", "naman", "nga", "po", "ko", "muna", "the", "my", "a",
];

/// What Tagalog puts before a verb, also an English one: "pacheck", "i-cut".
#[rustfmt::skip]
pub(super) const PREFIXES: &[&str] = &[
    "paki", "mag", "nag", "pa", "i",
];

/// A request with one of these asks for less, more or something else than the words around it.
#[rustfmt::skip]
pub(super) const REFUSED: &[&str] = &[
    "not", "don't", "dont", "without", "except", "but", "unless", "instead", "never", "no", "huwag",
    "wag", "hindi", "maliban", "walang", "wala", "pero", "if", "kung", "undo", "didn't",
    "shouldn't",
];

/// Openers of a question, which wants an answer and not an edit.
#[rustfmt::skip]
pub(super) const QUESTIONS: &[&str] = &[
    "how", "what", "why", "who", "where", "when", "which", "should", "does", "did", "paano",
    "bakit", "ano", "anong", "saan", "kailan", "sino",
];

#[rustfmt::skip]
pub(super) const COLORS: &[(&str, Color)] = &[
    ("yellow", Color::rgb(0xFF, 0xE1, 0x00)),
    ("white", Color::WHITE),
    ("black", Color::rgb(0x10, 0x10, 0x10)),
    ("red", Color::rgb(0xFF, 0x3B, 0x30)),
    ("orange", Color::rgb(0xFF, 0x8A, 0x1F)),
    ("green", Color::rgb(0x3D, 0xE0, 0x6A)),
    ("blue", Color::rgb(0x3D, 0x9B, 0xFF)),
    ("purple", Color::rgb(0xA8, 0x6B, 0xFF)),
    ("pink", Color::rgb(0xFF, 0x6F, 0xB5)),
    ("dilaw", Color::rgb(0xFF, 0xE1, 0x00)),
    ("puti", Color::WHITE),
    ("itim", Color::rgb(0x10, 0x10, 0x10)),
    ("pula", Color::rgb(0xFF, 0x3B, 0x30)),
    ("berde", Color::rgb(0x3D, 0xE0, 0x6A)),
    ("asul", Color::rgb(0x3D, 0x9B, 0xFF)),
    ("lila", Color::rgb(0xA8, 0x6B, 0xFF)),
    ("light blue", Color::rgb(0x8F, 0xD3, 0xFF)),
    ("gold", Color::rgb(0xF5, 0xC5, 0x42)),
    ("lime", Color::rgb(0x4A, 0xF2, 0x6C)),
];

#[rustfmt::skip]
pub(super) const SHAPES: &[(&str, &str)] = &[
    ("9:16", "9:16"),
    ("9x16", "9:16"),
    ("16:9", "16:9"),
    ("16x9", "16:9"),
    ("4:5", "4:5"),
    ("4x5", "4:5"),
    ("1:1", "1:1"),
    ("1x1", "1:1"),
    ("vertical", "9:16"),
    ("for tiktok", "9:16"),
    ("for reels", "9:16"),
    ("for a reel", "9:16"),
    ("for shorts", "9:16"),
    ("for youtube shorts", "9:16"),
    ("for stories", "9:16"),
    ("pang tiktok", "9:16"),
    ("pang reels", "9:16"),
    ("horizontal", "16:9"),
    ("landscape", "16:9"),
    ("widescreen", "16:9"),
    ("wide", "16:9"),
    ("for youtube", "16:9"),
    ("pang youtube", "16:9"),
    ("para sa tiktok", "9:16"),
    ("para sa reels", "9:16"),
    ("para sa youtube", "16:9"),
    ("pahiga", "16:9"),
    ("patayo", "9:16"),
    ("parisukat", "1:1"),
    ("kuwadrado", "1:1"),
    ("square", "1:1"),
    ("for the feed", "4:5"),
    ("for facebook feed", "4:5"),
    ("for the facebook feed", "4:5"),
    ("for instagram feed", "4:5"),
    ("for the instagram feed", "4:5"),
];

#[rustfmt::skip]
pub(super) const AREAS: &[(&str, &str)] = &[
    ("top left corner", "top_left"),
    ("top left", "top_left"),
    ("upper left corner", "top_left"),
    ("upper left", "top_left"),
    ("top right corner", "top_right"),
    ("top right", "top_right"),
    ("upper right corner", "top_right"),
    ("upper right", "top_right"),
    ("bottom left corner", "bottom_left"),
    ("bottom left", "bottom_left"),
    ("lower left corner", "bottom_left"),
    ("lower left", "bottom_left"),
    ("bottom right corner", "bottom_right"),
    ("bottom right", "bottom_right"),
    ("lower right corner", "bottom_right"),
    ("lower right", "bottom_right"),
    ("left side", "left"),
    ("left edge", "left"),
    ("kaliwang gilid", "left"),
    ("kaliwang side", "left"),
    ("right edge", "right"),
    ("kanang gilid", "right"),
    ("taas na kaliwa", "top_left"),
    ("kaliwang taas", "top_left"),
    ("taas na kanan", "top_right"),
    ("kanang taas", "top_right"),
    ("baba na kaliwa", "bottom_left"),
    ("kaliwang baba", "bottom_left"),
    ("baba na kanan", "bottom_right"),
    ("kanang baba", "bottom_right"),
    ("taas sa kanan", "top_right"),
    ("taas sa kaliwa", "top_left"),
    ("baba sa kanan", "bottom_right"),
    ("baba sa kaliwa", "bottom_left"),
    ("itaas na kanan", "top_right"),
    ("itaas na kaliwa", "top_left"),
    ("ibaba na kanan", "bottom_right"),
    ("ibabang kanan", "bottom_right"),
    ("ibabang kaliwa", "bottom_left"),
    ("kanang side", "right"),
    ("top side", "top"),
    ("top edge", "top"),
    ("bottom side", "bottom"),
    ("bottom edge", "bottom"),
    ("left", "left"),
    ("kaliwa", "left"),
    ("right side", "right"),
    ("right", "right"),
    ("kanan", "right"),
    ("top", "top"),
    ("taas", "top"),
    ("itaas", "top"),
    ("bottom", "bottom"),
    ("baba", "bottom"),
    ("ibaba", "bottom"),
    ("center", "center"),
    ("middle", "center"),
    ("gitna", "center"),
    ("full screen", "full"),
    ("fullscreen", "full"),
    ("buong screen", "full"),
];

/// Words that lead into something said in the video.
#[rustfmt::skip]
pub(super) const SPOKEN: &[&str] = &[
    "the part where i say", "the part where i said", "the parts where i say", "part where i say",
    "part where i said", "where i say", "where i said", "when i say", "when i said", "while i say",
    "while i said", "while saying", "when i mention", "while i mention", "as i say", "when saying",
    "the word", "the words", "the phrase", "the sentence", "the line", "yung sinabi kong",
    "yung part na sinabi ko", "yung part na sinasabi ko", "pag sinabi ko", "kapag sinabi ko",
    "pag sinabi kong", "kapag sinabi kong", "habang sinasabi ko", "habang sinasabi kong",
    "yung salitang", "ang salitang", "sinabi kong", "nung sinabi ko", "nung sinabi kong",
];

/// Words that lead into text for the screen.
#[rustfmt::skip]
pub(super) const WRITTEN: &[&str] = &[
    "that says", "saying", "which says", "with the text", "with the words", "with text",
    "that reads", "say", "says", "reading", "na nagsasabing", "na may nakasulat na",
    "na nakasulat ay", ":",
];

#[rustfmt::skip]
pub(super) const JOINS: &[&str] = &[
    "and", "then", "tapos", "tas", "saka", "tsaka", "tska", "plus", "pagkatapos", "&", "+", ",",
    ".", "at",
];

/// Words that point back at what was just asked for.
#[rustfmt::skip]
pub(super) const PRONOUNS: &[&str] = &[
    "it", "them", "'em", "mo", "nyo", "niyo",
];

#[rustfmt::skip]
pub(super) const NUMBERS: &[(&str, f64)] = &[
    ("half", 0.5),
    ("one", 1.0),
    ("a", 1.0),
    ("an", 1.0),
    ("two", 2.0),
    ("three", 3.0),
    ("four", 4.0),
    ("five", 5.0),
    ("six", 6.0),
    ("seven", 7.0),
    ("eight", 8.0),
    ("nine", 9.0),
    ("ten", 10.0),
    ("fifteen", 15.0),
    ("twenty", 20.0),
    ("thirty", 30.0),
    ("forty", 40.0),
    ("fifty", 50.0),
    ("sixty", 60.0),
    ("ninety", 90.0),
    ("isang", 1.0),
    ("dalawang", 2.0),
    ("tatlong", 3.0),
    ("limang", 5.0),
    ("sampung", 10.0),
];
