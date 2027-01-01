//! The words `understand` knows, English and Taglish. A new way to say something is one more string
//! in its row. Words are compared without their endings, so "pauses" and "pausing" need no entry.

use crate::project::Color;

/// A meaning and the ways people write it. Longer forms win over shorter ones.
#[rustfmt::skip]
pub(super) const MEANINGS: &[(&str, &[&str])] = &[
    ("REMOVE", &[
        "remove", "cut", "cut out", "delete", "take out", "take off", "take away", "get rid of",
        "erase", "drop", "kill", "eliminate", "edit out", "tanggalin", "tanggalan", "tanggal",
        "alisin", "alisan", "alis", "burahin", "putulin", "patayin", "no more", "scrap", "ditch",
        "lose", "ayoko na ng", "ayaw ko na ng", "take them out", "take it out", "shave",
        "shave off", "chop", "chop off",
    ]),
    // Takes pauses out, but only makes music shorter and captions tidier.
    ("TRIM", &[
        "trim", "trim out", "clear", "clear out", "clean out", "clean up", "snip", "gupitin",
        "bawasan", "kaltasin", "kaltasan",
    ]),
    ("ADD", &[
        "add", "ad", "put", "insert", "include", "give", "place", "show", "display", "add in",
        "put in", "throw in", "drop in", "pop in", "pop up", "pop", "pops in", "lagyan",
        "magdagdag", "dagdag", "dagdagan", "ilagay", "maglagay", "lagay", "ipakita", "pakita",
        "slap", "pakilagay", "bigyan", "isingit", "singit", "ipasok",
    ]),
    ("MAKE", &[
        "make", "turn", "turn into", "change", "convert", "switch", "set", "gawin", "gawing",
        "palitan", "transform",
    ]),
    ("USE", &["use", "apply", "try", "gamitin", "gamitan", "ipalit"]),
    ("MOVE", &["move", "shift", "ilipat", "iusog", "usog"]),
    ("OTHERCAM", &[
        "other camera", "other cam", "other angle", "next camera", "next cam", "another camera",
        "another angle", "different camera", "different angle", "kabilang camera", "kabilang cam",
        "kabilang angle", "ibang camera", "ibang angle", "isa pang camera",
    ]),
    ("CAMTURNS", &[
        "between cameras", "between the cameras", "between the two cameras", "between both cameras",
        "alternate cameras", "alternate the cameras", "alternate between the cameras",
        "alternate between cameras", "back and forth between the cameras",
        "salit salitan ang camera", "palit palitan ang camera",
    ]),
    ("CAM1", &["camera 1", "cam 1", "camera one", "first camera", "1st camera", "camera a", "cam a", "unang camera"]),
    ("CAM2", &["camera 2", "cam 2", "camera two", "second camera", "2nd camera", "camera b", "cam b", "pangalawang camera"]),
    ("CAM3", &["camera 3", "cam 3", "camera three", "third camera", "3rd camera", "camera c", "cam c", "pangatlong camera"]),
    ("CAM4", &["camera 4", "cam 4", "camera four", "fourth camera", "4th camera", "camera d", "cam d"]),
    // "Who is talking" asks for a name tag.
    ("WHOSPEAKS", &[
        "whoever speaks", "whoever talks", "whoever is speaking", "whoever is talking",
        "whoever's talking", "whoever's speaking",
        "who is speaking", "who speaks", "who talks", "the one who speaks",
        "the one who talks", "the one who is talking", "the one who is speaking",
        "the one talking", "the one speaking", "the person talking", "the person speaking",
        "the person who is talking", "the person who is speaking", "the person who speaks",
        "the person who talks", "the active speaker", "active speaker",
        "when the other one talks", "when the other person talks", "when the other one speaks",
        "when the other person speaks", "when the speaker changes", "to whoever speaks",
        "to whoever is talking", "to whoever talks", "to the one talking",
        "to the person talking", "to the person speaking", "to who is talking",
        "to whoever is speaking", "ang nagsasalita", "yung nagsasalita", "sa nagsasalita",
        "kung sino ang nagsasalita", "kung sino nagsasalita", "kung sino yung nagsasalita",
        "sino ang nagsasalita",
    ]),
    ("ENDWITH", &[
        "end with", "finish with", "close with", "end it with", "finish it with", "close it with",
        "end the video with", "tapusin sa", "tapusin ng", "tapusin ang video sa",
    ]),
    ("STARTWITH", &[
        "start with", "open with", "begin with", "start it with", "start the video with",
        "simulan ng", "umpisahan ng",
    ]),
    ("PAUSE", &[
        "too much silence", "too much dead air", "too much dead space", "too much waiting",
        "pause", "silence", "silent part", "silent bit", "silent moment", "quiet part", "quiet bit",
        "quiet moment", "dead air", "dead space", "dead spot", "gap", "awkward pause",
        "awkward silence", "empty part", "blank part",
        "patay na oras", "patay na hangin", "tahimik", "tahimik na parte", "tahimik na part",
        "katahimikan",
        "awkward gap", "breathing room", "waiting part", "waiting", "loading part",
        "loading screen", "patlang", "patlang na walang nagsasalita", "part na walang nagsasalita",
        "empty space", "mga hinto", "hinto", "mga hinto ko", "mga tigil ko",
        "part where nobody talks", "part where nobody is talking", "part where no one talks",
        "part where no one is talking", "part where nobody speaks", "part where nobody is speaking",
        "part where i'm not talking", "part where im not talking", "part where i don't talk",
        "part where i dont talk", "part where nothing is said", "part where there's no talking",
        "part where there is no talking", "part with no talking", "part without talking",
        "part when nobody talks", "part when nobody is talking", "when nobody talks",
        "when nobody is talking", "when no one is talking", "when i'm not talking",
        "when im not talking", "when nothing is said", "pag walang nagsasalita",
        "kapag walang nagsasalita", "kung saan walang nagsasalita", "pag tahimik", "kapag tahimik",
        "part na hindi ako nagsasalita", "part na di ako nagsasalita",
        "pag hindi ako nagsasalita", "pag di ako nagsasalita",
    ]),
    ("CUTLESS", &[
        "cut less", "fewer cuts", "too many cuts", "less cuts", "bring back the pauses",
        "restore the pauses", "restore the short pauses", "ibalik yung mga pause",
        "ibalik ang mga pause", "ibalik yung pause", "huwag masyadong i cut",
        "wag masyadong i cut", "wag masyado putol putol", "huwag masyado putol putol",
    ]),
    ("LONGPAUSE", &[
        "long pause", "long silence", "long gap", "mahabang pause", "mahahabang pause",
        "mahabang tahimik", "mahabang katahimikan", "mahahabang katahimikan",
    ]),
    ("TIGHT", &[
        "tight", "tighter", "tighten", "tighten up", "snappy", "snappier", "fast paced",
        "faster paced", "faster pace", "sikipan", "higpitan",
    ]),
    ("JUMPCUT", &["jump cut"]),
    ("PUNCHY", &["punchy", "punchier", "more punchy", "more energetic"]),
    ("RETAKE", &[
        "say some things twice", "says some things twice", "say things twice", "says things twice",
        "retake", "repeat", "repeated take", "repeated line", "repeated part", "double take",
        "bad take", "mistake", "false start", "repetition", "paulit ulit", "pagkakamali",
        "thing i said twice", "line i said twice", "part i said twice", "what i said twice",
        "line i repeated", "part i repeated", "thing i repeated", "what i repeated",
        "repeated sentence", "duplicate line", "extra take", "mga ulit", "ulit na linya",
        "mga ulit na linya", "inulit ko", "inulit kong linya", "inulit na linya", "nadobleng linya",
        "nadoble", "blooper", "flub", "stuff i said twice", "mali", "mali ko", "mga mali ko",
        "stumble", "part where i stumble", "where i stumble", "say um", "word i repeated",
        "inulit kong sinabi", "inulit kong salita",
    ]),
    ("FILLER", &[
        "um", "ums", "umm", "umms", "uhm", "uhms", "uh", "uhs", "uhh", "ah", "ahs", "ahh", "ahhs",
        "erm", "filler", "filler word", "stutter", "um and uh", "ums and uhs", "ums and ahs",
        "uhs and ums",
    ]),
    ("DOUBLED", &[
        "video already has captions", "video already has subtitles",
        "may captions na yung video", "may subtitles na yung video",
        "may captions na ang video", "may subtitles na ang video",
        "doble yung captions", "doble ang captions", "doble yung subtitles", "doble ang subtitles",
        "captions are doubled", "subtitles are doubled",
    ]),
    ("CAPTION", &[
        "caption", "subtitle", "sub", "caption it", "closed caption", "auto caption",
        "auto subtitle", "cc", "captionan", "i caption", "what i'm saying on the screen",
        "what im saying on the screen", "what i'm saying on screen", "what im saying on screen",
        "what i say on the screen", "what i say on screen", "words on the screen of what i'm saying",
        "words on the screen of what im saying", "words on the screen of what i say",
    ]),
    // The captions of a song, once they are there.
    ("LYRIC", &["lyric", "lyrics", "song words"]),
    // The colour of the word that is said.
    ("HIGHLIGHT", &["highlight", "highlight color", "highlight colour", "spoken word"]),
    ("BIG", &[
        "big", "bigger", "large", "larger", "enlarge", "huge", "lakihan", "palakihin", "malaki",
        "mas malaki", "malaking", "mas malaking", "increase", "size up", "scale up", "too small",
        "ang liit", "sobrang liit",
        "masyadong maliit", "can't read", "cant read", "hindi mabasa", "di mabasa",
        "easier to read", "easy to read", "hard to read", "more readable", "madaling basahin",
        "mas madaling basahin", "mahirap basahin", "ang hirap basahin", "paki laki",
    ]),
    ("SMALL", &[
        "small", "smaller", "tiny", "shrink", "reduce", "decrease", "liitan", "paliitin", "maliit",
        "mas maliit", "size down", "scale down", "too big", "ang laki", "sobrang laki",
        "masyadong malaki", "paki liit",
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
    ("TEXT", &[
        "text", "word", "letter", "letra", "titik", "copy line", "line of copy", "text line",
        "line of text", "mga salita",
    ]),
    ("MINIMAL", &["minimal", "minimalist", "subtle", "nothing fancy"]),
    // Only the captions have these.
    ("FIRSTLOOK", &[
        "white and yellow", "yellow and white", "default style", "default look", "original style",
        "puti at dilaw", "dilaw at puti",
        "usual style",
    ]),
    ("HYPE", &["hype", "hyped", "neon green", "lime green"]),
    ("CANDY", &["candy", "girly", "kikay"]),
    ("HANDWRITTEN", &[
        "handwritten", "hand written", "handwriting", "cursive", "script font", "brush font",
        "sulat kamay", "parang sulat kamay",
    ]),
    ("ELEGANT", &["elegant", "classy", "serif", "serif font", "wedding style", "sosyal"]),
    ("STORYTIME", &[
        "storytime", "story time", "typewriter", "appear as i say them",
        "appear as i speak", "appear as i talk", "appear word by word", "appear one by one",
        "show up as i say them", "show up as i talk", "build up as i talk",
        "lumalabas habang nagsasalita ako",
    ]),
    ("ARCADE", &[
        "arcade", "gaming", "gamer", "game", "video game", "pixel font", "8 bit", "8bit",
    ]),
    ("SUBTITLESTYLE", &[
        "subtitle style", "movie subtitle", "netflix style", "netflix", "like a movie subtitle",
        "like movie subtitle", "normal subtitle", "regular subtitle",
    ]),
    ("MUSIC", &[
        "music", "musik", "song", "bgm", "background music", "background song", "soundtrack",
        "music bed",
        "background track", "tugtog", "musika", "kanta", "as background", "as the background",
        "bilang background", "as background music", "bilang background music", "in the background",
    ]),
    ("CALM", &[
        "calm", "chill", "chill out", "soft", "relaxing", "lofi", "lo fi", "quiet", "chil",
        "mellow", "peaceful", "soothing", "kalmado", "kalmadong",
    ]),
    ("HAPPY", &[
        "happy", "energetic", "lively", "fun", "party", "cheerful", "funky", "groovy", "masaya",
        "masayang",
    ]),
    ("DROWN", &[
        "cover my voice", "cover his voice", "cover her voice", "cover the voice",
        "drown out my voice", "drown out his voice", "drown out her voice", "drown out the voice",
    ]),
    ("DUCK", &[
        "under my voice", "under the voice", "behind my voice", "ducked", "duck",
        "quieter when i talk", "quiet when i talk", "lower when i talk", "low when i talk",
        "quieter when i speak", "lower when i speak", "that ducks when i talk",
        "that ducks under my voice", "that goes down when i talk", "that gets quiet when i talk",
        "quieter while i talk", "quiet while i talk", "lower while i talk", "softer while i talk",
        "quieter while i speak", "mahina habang nagsasalita ako", "mahina pag nagsasalita ako",
        "that gets quieter when i talk", "that dips when i talk", "that dips when i speak",
        "hihina pag nagsasalita ako", "na hihina kapag nagsasalita ako",
        "na humihina pag nagsasalita ako",
    ]),
    // Where music is anyway.
    ("UNDER", &[
        "underneath", "behind it", "behind the whole thing", "behind the video",
        "behind the whole video", "under it", "under the video", "under the whole video",
        "under everything", "in the back", "sa likod",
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
        "over some part", "over some parts", "before export", "before i export",
        "before exporting", "way", "the whole time", "all the time", "when i move",
        "when i move around", "while i move", "kahit gumagalaw ako", "kahit gumalaw ako", "so bad",
        "can't see my face", "cant see my face", "can't see me", "cant see me",
        "di makita ang mukha ko", "di makita mukha ko", "can't hear myself", "cant hear myself",
        "for me", "to be honest", "tbh",
        "kahit konti lang", "if that's ok", "or something", "or somethin", "nothing else",
        "nothing else in the frame", "for a funny effect", "for a cool effect", "for effect",
        "for fun", "for a skit", "for my skit", "for my podcast", "for my store", "for my shop",
        "for my class", "like a reaction", "like a reaction video", "parang reaction",
        "parang reaction video", "gusto ko makita", "gusto ko lang makita", "para makita ko",
        "in close up shot", "in the close up shot", "in close ups", "in the close ups",
        "on both sides ng video", "pang podcast", "pang podcast ko", "pang ringtone",
        "pang ringtone ko", "pang benta", "with captions please", "catchy", "eye catching",
        "attention grabbing", "that grabs attention", "to grab attention", "that gets attention",
        "that stops the scroll",
    ]),
    // As little to do as an aside, and with only a thing beside it no wish to have more of that.
    ("DISLIKE", &[
        "i don't like it", "i dont like it", "ang pangit", "ang panget", "looks ugly",
    ]),
    ("TOOMANY", &[
        "too many", "way too many", "so many", "there are too many", "ang daming", "ang dami",
        "andaming", "sobrang daming", "sobrang dami", "masyadong marami", "masyadong maraming",
        "masyadong madami", "masyadong madaming",
    ]),
    ("PLATFORM", &[
        "for facebook", "for fb", "for fb post", "for a fb post", "for instagram", "for ig",
        "for an ig post", "for my feed", "para sa fb", "para sa facebook", "para sa ig",
        "for my ig feed", "for ig feed", "for my ig", "for my fb", "for my page", "for my fb page",
        "for facebook page", "for my facebook page", "for my channel", "pang instagram", "pang ig",
        "pang facebook", "pang fb", "pang feed", "para sa feed", "para sa feed ko",
    ]),
    ("SOUND", &[
        "sound effect", "sfx", "sound", "sound fx", "whoosh", "swoosh", "pop sound", "click sound",
        "tunog", "whoosh sound", "whooshes and pops", "pops and whooshes", "pops and clicks",
        "clicks and pops", "click",
    ]),
    ("HOOK", &[
        "hook", "opening line", "opening hook", "hook text", "opening text", "strong opening",
        "strong intro", "catchy opening", "catchy intro", "attention grabber", "catchy start",
        "strong start", "start with big words", "big words at the start", "start with big text",
    ]),
    ("TITLE", &[
        "title", "title it", "headline", "heading", "text overlay", "on screen text", "title card",
        "pamagat", "title screen", "title page", "intro title", "opening title", "main title",
    ]),
    ("STICKER", &["sticker", "emoji", "emoticon"]),
    ("NAMETAG", &[
        "name tag", "nametag", "lower third", "lowerthird", "name title", "name card", "name plate",
        "name label", "my name", "who i am", "who is talking", "who's talking", "name",
        "pangalan ko", "pangalan", "pangalan niya", "pangalan nya", "my name under me",
        "my name below me",
    ]),
    ("ENDCARD", &[
        "end card", "endcard", "end screen", "endscreen", "ending card", "closing card", "outro",
        "outro card", "cta", "call to action", "outro text", "follow me", "follow for more",
        "follow me for more", "follow me screen", "follow me for more screen", "subscribe screen",
        "thanks for watching",
    ]),
    ("ATEND", &[
        "at the end", "in the end", "to the end", "sa dulo", "sa huli", "sa end", "off the end",
        "from the end", "at the very end", "sa hulihan",
    ]),
    ("ATSTART", &[
        "at the start", "at the beginning", "to the start", "to the beginning", "sa simula",
        "sa umpisa", "in the beginning", "off the start", "from the start", "off the beginning",
        "from the beginning", "at the very start", "at the very beginning", "sa unahan",
    ]),
    // A part of the video by its name. What is above is a place for something too.
    ("START", &[
        "start", "beginning", "intro", "opening", "opening part", "first part", "beginning part",
        "simula", "umpisa", "unahan", "unang part", "unang parte", "simulan", "umpisahan",
    ]),
    ("MIDDLE", &["middle part", "center part", "gitnang part", "gitnang parte"]),
    ("END", &[
        "end", "ending", "last part", "end part", "dulo", "hulihan", "huling part", "huling parte",
    ]),
    ("PICTURE", &["picture", "photo", "image", "pic", "litrato", "larawan", "screenshot"]),
    ("FINDPICTURES", &[
        "find picture", "find free picture", "find some picture", "find some free picture", "find photo", "find free photo", "find image",
        "find footage", "find free footage", "find a picture", "search picture",
        "search for picture", "search for free picture", "look for picture",
        "look for free picture", "look for photo", "get free picture", "find b roll",
        "hanapan ng picture", "hanapan ng photo", "hanapan ng litrato", "hanapan ng larawan",
        "hanap picture", "hanap ng picture", "maghanap ng picture", "maghanap ng litrato",
        "humanap ng picture",
    ]),
    ("BROLL", &[
        "b roll", "broll", "cutaway", "b roll shot", "b roll footage", "b roll clip", "footage",
        "overlay footage", "extra footage",
    ]),
    ("ZOOM", &[
        "punch in", "punchin", "punch zoom", "zoom", "zoom in", "zoom cut", "jump zoom",
        "auto zoom", "zoom effect", "zoom ins", "punch ins",
    ]),
    ("ZOOMOUT", &["zoom out", "zoom it out", "zoom back out"]),
    ("NOZOOM", &[
        "no zoom", "don't zoom", "dont zoom", "don't zoom in", "dont zoom in", "stop zooming",
        "stop the zooming", "stop zooming in", "without zoom", "walang zoom", "wag i zoom",
        "huwag i zoom", "wag mag zoom", "wag zoom",
    ]),
    ("SLOW", &[
        "slow the video down", "slow the whole video down", "slow the whole thing down",
        "slow everything down",
        "slow", "slower", "slow down", "slow it down", "slow this down", "bagalan", "pabagalin",
        "mabagal", "mas mabagal", "slow this part down", "slow this clip down", "paki bagal",
    ]),
    // A moment drawn out. The whole video can only be slower.
    ("SLOWMO", &["slow motion", "slow mo", "slowmo", "in slow motion", "in slow mo"]),
    ("WAITING", &["boring part", "boring part where nothing is said", "walang nagsasalita"]),
    ("FAST", &[
        "speed the video up", "speed the whole video up", "speed the whole thing up",
        "speed everything up",
        "fast", "faster", "speed up", "speed it up", "speed this up", "fast forward", "quicken",
        "speed through", "skip through", "rush through", "bilisan", "pabilisin", "mabilis",
        "mas mabilis", "sped up", "speed this part up", "speed this clip up", "paki bilis",
    ]),
    ("SPEED", &["speed", "playback speed"]),
    ("HIDE", &[
        "hide", "blur", "blur out", "cover", "cover up", "censor", "takpan", "itago", "i blur",
        "palabuin", "blurry", "malabo", "palabuan", "out of focus", "blur effect",
    ]),
    ("BACKGROUND", &[
        "background", "bg", "behind me", "likod ko", "nasa likod ko", "what's behind me",
        "whats behind me", "what is behind me", "everything behind me", "stuff behind me",
        "background ko", "sa likod ko",
    ]),
    ("SHARPAGAIN", &[
        "unblur", "bring the background back", "bring back the background",
        "bring back my background", "put the background back", "put back the background",
        "restore the background", "restore my background", "ibalik ang background",
        "ibalik yung background",
    ]),
    ("CINEMATIC", &[
        "cinematic", "cinematic look", "movie look", "film look", "like a movie",
        "look like a movie", "look like a film", "like a film", "parang movie", "parang sine",
        "look cinematic", "look more cinematic", "more cinematic", "parang pelikula", "feel like a movie", "feel like a film", "movie like",
        "filmic", "cinematic style", "cinematic effect",
    ]),
    ("STYLE", &["style", "look", "vibe", "istilo", "estilo", "look pack", "itsura", "hitsura"]),
    ("SHORT", &[
        "short", "shorter", "shorten", "cut down", "trim down", "cut it down", "trim it down",
        "cut this down", "trim this down", "get it down", "bring it down", "get this down",
        "bring this down", "keep it short", "keep it under", "keep it to", "keep it within",
        "keep this short", "keep this under", "keep this to", "keep the video short",
        "keep the video under", "too long", "masyadong mahaba", "ang haba", "condense",
        "paikliin", "iklian", "maikli", "mas maikli", "paiksiin", "iksian", "tighten down",
    ]),
    ("VERSION", &["version", "cut version", "format", "mode", "size video"]),
    ("GIST", &[
        "keep the main point", "keep the important part", "keep the important bit",
        "keep the key point", "keep the highlight", "just the main point", "main point only",
        "yung importante lang", "yung importanteng part lang",
    ]),
    ("WHOLE", &[
        "without cropping", "don't crop", "dont crop", "do not crop", "no cropping",
        "show everything", "show the whole picture", "huwag i crop", "wag i crop",
        "show all of it", "keep everything visible", "don't cut anything off",
        "dont cut anything off", "without cutting anything off", "walang putol", "buo pa rin",
        "show the full picture", "show the entire picture", "whole picture", "full picture",
        "entire picture", "buong picture", "buong litrato", "fit the picture",
        "fit the whole picture", "fit them in", "fit it in", "fit everything in", "is cut off",
        "are cut off", "being cut off", "gets cut off", "huwag icrop", "wag icrop",
    ]),
    ("BARS", &[
        "with black bars", "with bars", "black bar", "bar", "itim na gilid",
        "black bars sa taas at baba", "black bars at the top and bottom",
        "black bars on the top and bottom", "black bars on top and bottom", "itim sa taas at baba",
    ]),
    ("SIDE", &[
        "side", "border", "gilid", "mga gilid", "sa gilid", "space on the side", "empty side",
        "bakante sa gilid", "bakante", "empty space on the side", "both sides", "both side",
        "magkabilang gilid", "sa magkabilang gilid",
    ]),
    ("FILLFRAME", &[
        "screen bigger", "screen larger", "screen fill the whole frame", "screen fill the frame",
        "fill the frame", "fill the whole frame", "fill the screen", "fill the whole screen",
        "edge to edge", "sagarin sa screen",
    ]),
    ("FILL", &[
        "fill", "fill in", "fill up", "punuin", "punan", "instead of cropping",
        "instead of cropping it", "instead of cutting it off",
    ]),
    ("STARTOVER", &[
        "start over", "start again", "from scratch", "start from scratch", "reset",
        "reset the edit", "reset everything", "undo everything", "undo all",
        "go back to the first draft", "back to the first draft", "first draft", "ulitin lahat",
        "ulitin mula simula", "ibalik sa umpisa", "ibalik sa simula", "simula ulit",
        "original edit", "back to the original", "go back to the original", "revert everything",
        "ulitin sa umpisa", "ulitin natin sa umpisa", "start fresh", "start ulit",
        "scrap everything", "scrap all my edits", "scrap my edits", "remove all my edits",
        "undo all my edits", "original back", "the original back", "balik sa umpisa",
        "balik sa simula", "back to the first version",
        "back to the very first version", "back to the original version", "very first version",
        "first version", "sa unang version", "take me back to the first version",
        "take me back to the very first version", "take it back to the first version",
        "take me back to the start", "bring back the first version",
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
        "buong vid", "whole vid", "whole edit", "everything", "kada", "bawat",
    ]),
    ("EACHCUT", &[
        "every cut", "each cut", "all cuts", "all the cuts", "on every cut", "on cuts",
        "on the cuts", "between cuts", "between the cuts", "between every cut", "between clips",
        "between the clips", "between every clip", "between each clip", "between all clips",
        "between all the clips", "in between clips", "in between the clips", "between scenes",
        "between shots", "between the shots", "between pictures", "between the pictures",
        "between photos", "between the photos", "between videos", "between the videos",
        "between every shot", "between each shot", "between all shots", "between every scene",
        "between each scene", "between my clips", "between all my clips",
        "between each one", "every clip", "each clip", "all clips", "all the clips", "all my clips",
        "bawat cut", "bawat clip", "bawat putol", "kada cut", "kada clip", "kada putol",
        "lahat ng cut", "lahat ng clip", "sa mga cut", "sa mga putol", "from one clip to the next",
        "from clip to clip", "from one shot to the next", "lipat ng clips", "lipat ng eksena",
        "palit ng eksena", "palit ng clips", "lipat ng clip", "lipat ng mga clip",
        "lipat ng mga clips",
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
        "bahagya", "medyo", "onti", "ng onti", "kaunti", "ng kaunti",
    ]),
    ("MORE", &["more", "extra", "pa ng", "mas"]),
    ("LESS", &["less", "not so much", "not as much"]),
    ("STRONG", &[
        "strong", "stronger", "strongly", "heavy", "intense", "a lot", "very", "super", "extreme",
        "much", "sobra", "sobrang", "todo", "full on",
    ]),
    ("LIGHT", &["light", "slight", "mild", "kaunting", "konting"]),
    // A little of an effect, and a kind of music.
    ("GENTLE", &["gentle"]),
    ("SMOOTH", &[
        "smooth", "smoother", "smoothly", "seamless", "clean cut", "swabe", "more smooth", "smooth out",
        "even out", "makinis", "mas makinis", "pakinisin", "pakinis", "pakinisan", "kinisin",
        "i smooth",
    ]),

    // Sound.
    ("VOICE", &[
        "voice", "my voice", "boses", "boses ko", "vocals", "my talking", "speech", "my speech",
        "what i say", "what i'm saying", "dialogue", "dialog", "spoken content",
    ]),
    ("VOICEOVER", &[
        "voice over", "voiceover", "voice overs", "narration", "narrator", "ai voice",
        "text to speech", "tts", "ai voiceover", "ai voice over",
    ]),
    ("READ", &[
        "read", "read out", "read out loud", "read this out loud", "read it out loud", "read aloud",
        "out loud", "aloud", "narrate", "basahin", "pabasa", "ipabasa", "pakibasa", "paki basa",
        "pakibasa po", "basahin nang malakas", "basahin ng malakas", "pakibasa nang malakas",
        "pakibasa ng malakas", "nang malakas", "magsabi", "magbasa", "someone read",
        "have someone read", "someone to read", "someone say",
    ]),
    ("AUDIO", &["audio", "original sound", "original audio", "sound of the video", "tunog ng video"]),
    ("DETACH", &[
        "extract", "detach", "separate", "split", "split off", "unlink", "pull out", "ihiwalay",
        "hiwalay", "paghiwalayin", "pahiwalay",
    ]),
    ("FIX", &["fix", "ayusin", "paayos", "repair"]),
    ("OWNTRACK", &[
        "own track", "its own track", "separate track", "sariling track", "sarili nyang track",
        "sarili niyang track", "ibang track", "hiwalay na track", "another track", "own layer",
        "its own layer", "sarili nyang layer", "sariling layer", "separate layer",
        "onto its own track", "onto its own layer",
    ]),
    ("SAVE", &["save", "export", "download", "i save", "i export", "i download", "pa download"]),
    ("NOISE", &[
        "noise", "background noise", "ingay", "ingay sa likod", "ingay sa background", "hiss",
        "hum", "static", "wind noise", "background sound", "noisy", "maingay", "ang ingay",
        "sobrang ingay", "too noisy", "wind sound", "aircon sound", "loud fan", "fan noise",
        "traffic noise", "buzz", "buzzing", "humming", "hissing", "maingay yung background",
        "ingay ng background", "ingay ng hangin", "ingay ng aircon", "ingay ng electric fan",
        "ingay sa paligid", "crackling", "aircon noise", "ac noise", "noise ng aircon",
        "noise ng electric fan", "ingay ng sasakyan", "ingay ng mga sasakyan",
        "ingay ng kapitbahay", "ingay ng tao", "ingay ng mga tao", "ingay ng manok", "ingay ng aso",
        "background hiss", "background hum", "hum in the background", "noise in the background",
        "street noise", "crowd noise", "ugong", "maingay sa likod", "humm",
        "humm in the background",
    ]),
    ("DENOISE", &[
        "denoise", "noise removal", "noise reduction", "noise cancelling", "noise cancel",
        "keep only my voice", "only keep my voice", "only my voice", "just my voice",
        "boses ko lang ang marinig", "boses ko lang sana marinig", "boses ko lang marinig",
    ]),
    ("CLEANVOICE", &[
        "clean up my voice", "clean my voice", "clean up the voice", "clean the voice",
        "clean voice", "clean up the audio", "clean the audio", "clean audio", "clean up my audio",
        "clean up the sound", "clean the sound", "linisin ang audio", "linisin ang boses",
        "linisin ang boses ko", "linisin ang tunog", "linisin yung audio", "linisin yung boses ko",
        "linisin yung tunog", "studio quality", "even out my voice", "even out the voice",
        "even out the volume", "even out the audio", "even out the sound",
        "make my voice sound better", "make the voice sound better", "make my voice better",
        "make the audio sound better", "make the audio better", "make the sound better",
        "improve the audio", "improve my audio", "improve my voice", "improve the sound",
        "fix the audio", "fix my audio", "fix the sound", "ayusin ang audio", "ayusin yung audio",
    ]),
    ("CLEARER", &[
        "clear", "clearer", "crystal clear", "malinaw", "mas malinaw", "linawin", "audible",
    ]),
    ("LOUDER", &[
        "loud", "louder", "turn up", "turn it up", "increase the volume", "volume up", "boost",
        "lakasan", "palakasin", "malakas", "mas malakas", "palakasan", "louder than the music",
        "too quiet", "can't hear", "cant hear", "can't be heard", "hard to hear", "hindi marinig",
        "di marinig", "hindi ko marinig", "di ko marinig", "ang hina", "sobrang hina",
        "masyadong mahina", "medyo mahina", "paki lakas", "far away", "sounds far away",
    ]),
    // A voice that is weak should be louder, and weak music is what was asked for.
    ("FAINT", &["mahina"]),
    ("SOFTLY", &["mahina lang", "mahina lang po", "mahina lang sana"]),
    ("QUIETER", &[
        "quieter", "turn down", "turn it down", "volume down", "softer", "hinaan",
        "pahinaan", "pahinain", "mas mahina", "too loud", "ang lakas", "masyadong malakas",
        "sobrang lakas", "less loud", "not so loud", "medyo malakas", "malakas kasi",
        "malakas masyado", "too much", "hinahina", "so loud", "it's so loud", "its so loud",
        "it's too loud", "super loud", "is so loud", "paki hina", "quietly", "softly",
        "low volume",
    ]),
    // Quieter for a sound, and further down for what is on the picture: see `understand::settle`.
    ("LOWER", &["lower", "down", "low", "babaan"]),
    ("MUSICUP", &["music up", "song up", "bgm up", "background music up"]),
    ("VOICEUP", &[
        "make me louder", "make him louder", "make her louder", "make them louder",
        "lakasan siya", "palakasin siya",
        "voice up", "my voice up", "boses up", "cant hear myself over the song",
        "can't hear myself over the song", "cant hear myself over the music",
        "can't hear myself over the music", "cant hear me over the music",
        "can't hear me over the music", "can't hear me", "cant hear me", "can barely hear me",
        "hard to hear me", "hindi ako marinig", "di ako marinig", "hindi ako naririnig",
    ]),
    ("SOUNDSUP", &["sound effects up", "sfx up"]),
    ("VOLUME", &["volume", "sound level", "audio level"]),
    ("MUTE", &[
        "mute", "i mute", "turn off the audio", "turn the audio off", "turn off the volume",
        "turn the volume off", "audio off", "volume off",
        "without any sound", "patahimikin", "silent", "no audio", "no audio at all",
        "no sound at all", "walang tunog", "walang sound", "walang audio",
    ]),
    ("MUTESOUND", &[
        "turn off the sound", "turn the sound off", "turn off sound", "sound off", "remove the sound",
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
        "ibalik ang audio", "ibalik yung audio", "turn the audio back on", "bring back the audio",
        "bring the audio back",
    ]),
    ("ROBOT", &["robot", "robotic", "parang robot", "like a robot"]),
    ("DEEP", &[
        "deep", "deeper", "malalim", "mas malalim", "palaliman", "lower pitch", "low pitch",
        "lower pitched", "low pitched", "like a movie trailer", "like a movie trailer guy",
        "movie trailer voice", "kontrabida", "pang kontrabida", "villain", "like a villain",
        "super lalim", "sobrang lalim",
    ]),
    ("HIGHVOICE", &[
        "chipmunk", "high pitched", "higher pitched", "high pitch", "higher pitch", "squeaky",
        "matinis", "helium", "like a chipmunk", "pang chipmunk", "parang chipmunk", "tinisan",
        "patinisin",
    ]),
    ("PHONECALL", &[
        "phone call", "phone", "telephone", "over the phone", "talking on the phone",
        "like a phone call", "parang nasa phone", "parang tawag", "through a phone", "on the phone",
        "parang nasa telepono", "telepono", "parang nasa phone call", "nasa phone call",
        "old phone", "from an old phone", "calling from a phone", "calling from an old phone",
    ]),
    ("MEGAPHONE", &["megaphone", "loudspeaker", "bullhorn"]),
    ("RADIO", &["radio", "old radio", "walkie talkie", "parang radyo", "radyo"]),
    ("ECHO", &["echo", "echoey", "echoing", "may echo"]),
    ("CAVE", &[
        "cave", "kweba", "inside a cave", "loob ng kweba", "nasa loob ng kweba", "kuweba",
        "in a cave", "loob ng kuweba", "nasa kweba",
    ]),
    ("UNDERWATER", &["underwater", "under water", "ilalim ng tubig", "nasa ilalim ng tubig"]),
    ("PADS", &[
        "pads", "soft pads", "ambient", "ambient pads", "spacey", "atmospheric", "ethereal",
    ]),
    ("PLUCKS", &["plucks", "gentle plucks", "plucked guitar"]),
    ("NIGHTFOREST", &["night forest", "forest at night", "crickets", "kuliglig"]),
    ("LIGHTBEAT", &["light beat", "soft beat", "chill beat", "upbeat"]),

    // Clips and time.
    ("FREEZE", &[
        "freeze", "freeze frame", "freeze the frame", "hold the frame", "hold the picture",
        "hold the shot", "pause the picture", "pause the frame", "pause the video", "i freeze",
        "patigilin", "itigil", "ihinto", "pahinto", "i hold", "stop the frame", "pahintuin", "hold",
        "stop the picture", "still frame", "naka pause", "make it stop", "freeze the screen",
        "freeze the video", "freeze the picture", "freeze the clip", "freeze the shot",
        "freeze my face",
    ]),
    ("STOPVIDEO", &[
        "stop the video", "stop video", "stop it", "i stop ang video", "i stop yung video",
        "i stop ung video", "i stop mo", "itigil ang video", "itigil yung video",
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
    ("FASTIN", &[
        "fast in", "fast at the start", "start fast", "fast then normal", "fast then slow",
        "start fast then slow down", "mabilis tapos mabagal", "bibilis tapos babagal",
        "bibilis tapos dahan dahan babagal", "bibilis tapos dahan dahang babagal",
        "mabilis tapos dahan dahan babagal", "fast first then ease into slow",
        "fast first then slow",
    ]),
    ("FASTOUT", &[
        "fast out", "fast at the end", "end fast", "normal then fast", "slow then fast",
        "start slow then speed up", "mabagal tapos mabilis", "babagal tapos bibilis",
        "mabagal tapos dahan dahan bibilis", "unti unti bumibilis", "unti unting bumibilis",
        "slow first then fast",
    ]),
    ("SLOWMIDDLE", &[
        "slow middle", "slow in the middle", "fast slow fast", "bagal sa gitna",
        "fast then slow then fast", "fast then slow then fast again", "fast slow then fast",
        "mabilis tapos mabagal tapos mabilis", "mabilis babagal sa gitna", "bumagal sa gitna",
        "bagalan sa gitna",
    ]),
    ("FASTMIDDLE", &[
        "fast middle", "fast in the middle", "slow fast slow", "slow then fast then slow",
        "slow then fast then slow again", "bilisan sa gitna", "bumilis sa gitna",
    ]),
    ("PULSE", &["pulse", "pulsing", "pulse to the beat", "heartbeat", "bounce", "bouncing"]),
    ("STEADY", &[
        "steady", "stable", "stabilize", "stabilise", "stabilization", "shaky", "too shaky",
        "less shaky", "not shaky", "wobbly", "too wobbly", "camera shake", "alog", "maalog",
        "ang alog", "sobrang alog", "masyadong maalog", "maalog na kuha", "i stabilize", "i steady",
        "nanginginig", "magalaw", "maalog kasi", "anti shake", "take out the shake",
        "take the shake out", "smooth out the shake", "hands were shaking", "hands are shaking",
        "shaky shot", "shaky clip", "shaky footage", "shaky video", "shaky part", "hand is shaking",
        "hand was shaking", "hands shaking", "nanginginig kamay ko", "stop the wobble",
        "stop the shaking", "take the wobble out", "parang nakatripod", "parang naka tripod",
        "like on a tripod", "like im on a tripod", "like it was on a tripod",
        "hands shake too much", "hand shakes too much", "hands were so shaky", "hands were shaky",
        "hand was so shaky", "stabalize", "stabelize",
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
        "kong sundan", "akong sundan", "lagi akong nasa gitna ng frame", "laging nasa gitna ako",
        "panatilihin mo akong nasa gitna", "panatilihin akong nasa gitna", "keep up with me",
        "kahit gumagalaw", "kahit palakad lakad ako", "kahit naglalakad ako", "even if i move",
        "even if i move around", "even when i move", "even when i move around", "camera stay on me",
        "stay on me", "stay on my face", "nasa center ako", "nasa gitna pa rin ako",
        "nasa center pa rin ako", "sundan ako ng camera",
    ]),
    ("BEAT", &[
        "beat", "beat of the music", "beat of the song", "drum", "rhythm", "drum hit",
        "beat ng music", "beat ng kanta", "beat ng tugtog", "palo ng drum",
        "bagsak ng kanta", "bagsak ng beat", "bagsak ng tugtog",
        "right when the drums hit", "when the drums hit", "when the beat drops",
        "when the beat hits", "on the drums", "tempo", "kada beat", "bawat beat",
    ]),
    ("CUTTOBEAT", &[
        "cut to the beat", "cut to beat", "cut it to the beat", "cut on the beat", "cut on beat",
        "cut with the beat", "cut to the music", "cut to the song", "cut to music",
        "cut with the music", "cut it to the music", "cut it to the song", "cut the video to the beat",
        "cut the video to the music", "cut the video to the song", "cut the clip to the music",
        "cut the clip to the song", "cut everything to the beat", "cut everything to the music",
        "cut everything to the song", "cut sa beat", "cut sa music",
        "cut sa tugtog", "putol sa beat", "putol sa tugtog", "putol sa music", "putol sa kanta",
        "cut sa kanta", "cut sa beat ng music", "cut hit the beat", "cut land on the beat",
        "cut in time with the music", "clips change on the beat", "change on the beat",
        "cut match the beat", "cut match the music",
    ]),
    ("MORECUTS", &[
        "cut faster", "cut it faster", "cut the video faster", "cut quicker", "cut more often",
        "more cuts", "faster cuts", "quicker cuts", "make the cuts faster", "make cuts faster",
        "make the cuts quicker", "make the shots shorter", "shorter shots", "shorter clips",
        "change shots faster", "change the clips faster", "switch clips faster",
        "faster paced", "fast paced", "more fast paced", "quicker pace", "faster pace",
        "bilisan ang cuts", "bilisan mo ang cuts", "bilisan mo yung cuts", "bilisan ang palit",
        "mas mabilis na cuts", "mas mabilis na palit", "mas maraming cuts", "dagdagan ang cuts",
        "bilisan ang mga cut", "bilisan yung mga cut", "bilisan yung palit", "mas mabilis yung cuts",
        "mas mabilis yung mga cut", "mas mabilis ang cuts", "mas mabilis ang mga cut",
        "mas mabilis na mga cut", "mas mabilis yung palit", "bilisan yung palit ng clips",
        "bilisan ang palit ng clips",
    ]),
    ("SYNC", &[
        "sync", "sync up", "match", "match up", "align", "line up", "snap", "hit", "land on",
        "land", "isabay", "sabay", "pasabay", "itugma", "tumama", "i sync", "i match", "right when",
        "exactly when", "switch right when", "change right when", "switch exactly when",
        "change exactly when", "switch when", "change when", "switch on", "change on", "switch to",
        "lands on", "i sabay",
    ]),
    ("MARK", &["mark", "marker", "i mark", "markahan", "guhit", "tanda", "put a mark"]),
    ("ONBEAT", &[
        "on the beat", "to the beat", "on beat", "with the beat", "to the rhythm", "sa beat",
        "sa tempo", "sa beat ng music", "sa beat ng kanta", "sa beat ng tugtog",
    ]),
    ("WHEREBEAT", &[
        "where the music hits", "where the beat hits", "where the beat drops", "where the drums hit",
        "pumapalo yung kanta", "kung saan pumapalo yung kanta", "kung saan pumapalo ang kanta",
        "kung saan pumapalo ang tugtog", "kung saan pumapalo yung tugtog",
        "where the beats are", "where the beat is", "where the beats hit", "where the beats land",
        "kung saan ang beat", "saan ang beat", "kung nasaan ang beat", "nasaan ang beat",
    ]),
    ("HERECUT", &[
        "between this clip and the next", "between this clip and the next one",
        "between this and the next clip", "between these two clips", "between the two clips",
        "pagitan ng dalawang clip", "pagitan ng dalawang clips", "pagitan ng dalawang eksena",
        "sa pagitan ng dalawang clip", "sa pagitan ng dalawang eksena",
    ]),
    ("TIMELINE", &["timeline", "on the timeline", "in the timeline", "sa timeline"]),

    // Colour and effects.
    ("FILTER", &["filter", "color filter", "color look", "color preset", "preset"]),
    ("EFFECT", &["effect", "fx", "video effect", "special effect"]),
    ("BLACKWHITE", &[
        "black and white", "black n white", "black & white", "b&w", "bw", "monochrome", "grayscale",
        "greyscale", "itim at puti", "black white", "black an white", "black nd white",
    ]),
    ("NOIR", &["noir", "film noir"]),
    ("VINTAGE", &[
        "vintage", "retro", "old school", "old movie", "old film", "like an old movie",
        "like an old film", "look like an old movie", "look like an old film", "lumang pelikula",
        "parang lumang pelikula", "lumang movie", "parang lumang movie", "old photo", "look old",
        "makaluma", "antique", "old timey", "vintage film look", "old film look", "vintage look",
        "vintage film", "vintage movie look", "lumang litrato", "parang lumang litrato",
        "lumang picture", "warm vintage",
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
        "mas maliwanag", "palinawin", "to dark", "paki liwanag",
    ]),
    ("DARK", &[
        "dark", "darker", "darken", "dim", "dimmer", "too bright", "so bright", "ang liwanag",
        "sobrang liwanag", "masyadong maliwanag", "padilimin", "mas madilim", "madilim",
    ]),
    ("WARM", &[
        "warm", "warmer", "warm up", "warm color", "warm tone", "mas mainit", "mainit", "summer",
        "summery", "warm summer",
    ]),
    ("COOL", &[
        "cooler", "cold", "colder", "cool color", "cool tone", "bluish", "bluer", "malamig",
        "mas malamig",
    ]),
    ("VIVID", &[
        "vibrant", "vivid", "colorful", "colourful", "saturated", "saturation", "color pop",
        "colour pop", "make the color pop", "more color", "more colour", "makulay", "mas makulay",
        "patingkadin", "patingkad", "matingkad", "mas matingkad", "looks dull", "too dull",
        "looks pale", "maputla", "buhayin ang kulay", "buhayin yung kulay", "boost the color",
        "color more alive", "saturate", "namumutla", "mas buhay",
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
        "like an old tape", "like an old vhs tape", "old camcorder", "old home video",
        "home video look", "parang lumang camcorder", "old camera", "grainy old camera",
        "old camera effect", "lumang vhs", "parang lumang vhs",
    ]),
    ("SHAKE", &[
        "shake", "shaking", "screen shake", "earthquake", "alugin", "paalugin", "yugyugin",
        "shake the screen", "shake the camera", "shake the video", "shake the picture", "shake it",
        "paalugin yung screen", "alugin yung screen", "alugin ang screen",
    ]),
    ("SKIN", &["skin", "balat", "kutis"]),
    ("RETOUCH", &[
        "retouch", "touch up", "beautify", "beauty filter", "beauty mode", "beauty effect", "airbrush",
        "i retouch",
    ]),
    ("PIMPLE", &[
        "pimple", "acne", "zit", "blemish", "breakout", "dark spot", "tigyawat", "taghiyawat",
        "wrinkle", "fine line", "kulubot", "pore",
        "oily skin", "oily face", "shiny skin", "shiny face",
    ]),
    ("GLITCH", &["glitch", "glitchy", "glitch out", "rgb split", "chromatic aberration"]),
    ("GRAIN", &["grain", "film grain", "grainy"]),
    ("GLOW", &[
        "glow", "glowing", "glowy", "dreamy", "dreamy glow", "dreamy glowy", "dreamy haze",
        "glowy haze", "hazy", "haze", "soft glow",
    ]),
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
    ("SLIDEUP", &["slide up", "push up"]),
    ("SLIDEDOWN", &["slide down", "push down"]),
    ("SPIN", &["spin", "spinning", "rotate", "paikutin", "umikot"]),
    ("WHIP", &["whip", "whip pan", "swipe", "fast swipe"]),
    ("WIPE", &["wipe"]),
    ("CIRCLE", &["circle", "iris"]),
    ("FLASH", &["flash", "white flash", "camera flash"]),

    // Where the captions go.
    ("HIGHER", &[
        "higher", "higher up", "move up", "move it up", "raise", "taasan", "iakyat", "mas mataas",
        "too low", "ang baba ng", "masyadong mababa",
    ]),
    ("LOWERPLACE", &[
        "lower down", "move down", "move it down", "mas mababa", "too high", "ang taas ng",
        "masyadong mataas",
    ]),
    ("OFFFACE", &[
        "off my face", "off the face", "off her face", "off his face", "off my mouth",
        "off the mouth", "away from my face", "away from the face", "clear of my face",
        "clear of the face", "covers my face", "covers the face", "covering my face",
        "covering the face", "covering my mouth", "never cover my face", "never cover the face",
        "never cover the mouth", "never cover my mouth", "don't cover my face",
        "dont cover my face", "natatakpan ang mukha ko", "natatakpan yung mukha ko",
        "tinatakpan ang mukha ko", "tinatakpan yung mukha ko", "not on my face", "wag sa mukha",
        "wag sa mukha ko", "huwag sa mukha", "huwag sa mukha ko", "wag takpan ang mukha ko",
        "wag takpan yung mukha ko", "wag takpan mukha ko", "huwag takpan ang mukha ko",
        "huwag takpan yung mukha ko",
    ]),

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
        "ipakita lang", "only want",
    ]),
    ("KEEP", &["keep", "itira"]),
    ("BEST", &[
        "best", "best part", "best bit", "best moment", "strongest", "pinakamaganda",
        "pinaka maganda", "pinakamagandang part",
    ]),
    ("ONLY", &[
        "only", "alone", "by itself", "just the audio", "just the sound", "no picture", "no video",
        "without the video", "without the picture", "without video", "walang video",
        "walang picture",
    ]),
    ("EACHHALF", &[
        "me on one half", "me on one side", "ako sa kabila", "on the other", "on the other half",
        "on the other side", "same size kami", "same size", "next to", "beside", "both",
        "both of us",
    ]),
    ("CORNER", &[
        "corner", "in the corner", "in a corner", "sulok", "sa sulok", "nasa sulok", "sa may sulok",
        "kanto", "sa kanto",
    ]),
    ("PIP", &[
        "picture in picture", "pip", "corner picture", "small window", "facecam style", "small box",
        "maliit na box", "in a small box", "little box", "sa maliit na box",
    ]),
    ("SIDEBYSIDE", &[
        "side by side", "split screen", "splitscreen", "next to each other", "beside each other",
        "magkatabi", "pagtabihin", "itabi", "duet", "duet style", "tabi kami", "magkatabi kami",
        "pagtabihin kami", "split the screen", "hatiin yung screen", "hatiin ang screen",
        "hati ang screen", "hati sa screen", "hati yung screen", "katabi ko", "beside my video",
        "next to my video", "next to the video",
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

/// What somebody can cover on a recorded screen. Outside that request "name" can be a name tag.
#[rustfmt::skip]
pub(super) const SCREEN_TEXT: &[(&str, &[&str])] = &[
    ("names", &["name", "names", "people's names", "pangalan", "pangalan ng tao"]),
    ("links", &["link", "links", "url", "urls", "linkedin link", "linkedin links", "linkedin urls"]),
    ("handles", &["username", "usernames", "user names", "handle", "handles", "@names", "@handles"]),
    ("emails", &["email", "emails", "email address", "email addresses"]),
    ("numbers", &["phone number", "phone numbers", "cellphone number", "cellphone numbers",
        "mobile number", "mobile numbers", "cell number", "cell numbers"]),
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
    "something", "anything", "really", "actually", "btw", "omg",
    "stuff", "gonna", "gotta", "kinda", "thanks", "thank", "salamat", "&", "+", ",", ".", "veecut",
    "even",
    "vlog", "sure", "exactly",
    // Tagalog
    "ang", "ng", "sa", "yung", "'yung", "iyong", "mga", "mo", "ko", "ako", "naman", "nga", "po",
    "lang", "na", "pa", "ba", "kasi", "para", "at", "ito", "'to", "itong", "etong", "tong",
    "'tong", "pwede", "pwedeng", "puwede", "puwedeng", "paki", "pakiusap", "gusto", "gustong",
    "nito", "niyan", "yan", "'yan", "iyan", "natin", "siya", "tapos", "saka", "nang", "may", "akong", "kong", "din", "rin", "i", "mong", "ka",
    "tol", "boss", "lods", "bes", "nyo", "niyo", "kayo", "sana", "bang", "nung", "nong", "nitong",
    "tsaka", "tska", "tas", "pala", "muna", "nalang", "talaga", "masyado", "tayo", "kami", "ulit",
    "parang", "yun", "yon", "ung", "nun", "eh", "ha", "lagi", "nandyan", "andyan", "dyan", "diyan",
    "ganyan", "ganun", "nyang", "niyang", "aking", "kailangan", "kailangang",
    // Typed the way people talk.
    "lol", "haha", "hahaha", "hahahaha", "hehe", "thx", "ty", "tnx", "u", "r", "ur", "im", "i'm",
    "ill", "nmn", "ppl", "lng", "huhu", "sorry", "yata", "teh", "da", "ma", "mag", "nag", "feel", "dapat", "should", "way", "hala", "theres", "there's", "thats", "that's", "maybe", "always", "bro", "dude", "guys", "must",
];

/// Small words that may stand inside a longer form: "ibalik mo na lang sa umpisa".
#[rustfmt::skip]
pub(super) const PARTICLES: &[&str] = &[
    "mo", "na", "lang", "nalang", "naman", "nga", "po", "ko", "muna", "the", "my", "a", "lagi",
];

/// What Tagalog puts before a verb, also an English one: "pacheck", "i-cut".
#[rustfmt::skip]
pub(super) const PREFIXES: &[&str] = &[
    "paki", "mag", "nag", "pa", "i",
];

/// Right words that look like a slip of one the reader knows.
#[rustfmt::skip]
pub(super) const RIGHT: &[&str] = &[
    "sunday", "store", "stores", "reaction", "reactions", "drowning", "likot", "malikot", "stay",
    "brown", "horse", "house", "class", "price", "prices", "names", "shirt", "short", "shorts",
    "taong", "ilong", "smart", "clock", "clocks", "funny", "lovely", "likely", "boring", "write",
    "writes", "wrote", "front",
];

/// What people do to an edit. A sentence with one of them asks for it, unless it only tells what was
/// done; see `understand::mood`.
#[rustfmt::skip]
pub(super) const DEEDS: &[&str] = &[
    "REMOVE", "TRIM", "ADD", "MAKE", "USE", "HIDE", "ENDWITH", "SAVE", "READ", "FIX", "DETACH",
    "FREEZE", "STOPVIDEO", "REVERSE", "FOLLOW", "SYNC", "CUTTOBEAT", "MORECUTS", "MARK", "MUTE", "MUTESOUND",
    "UNMUTE", "MIRROR", "CROP", "CROPOUT", "STARTOVER", "CHECK", "DENOISE", "CLEANVOICE", "FILL",
    "SHARPAGAIN", "ONLYSHOW", "MOVE", "NOZOOM",
];

/// Things that are put into an edit. "Yung music" is the music that is there already.
#[rustfmt::skip]
pub(super) const ADDED: &[&str] = &[
    "CAPTION", "MUSIC", "SOUND", "HOOK", "TITLE", "STICKER", "NAMETAG", "ENDCARD", "PICTURE",
    "BROLL", "ZOOM", "TRANSITION", "EFFECT", "FILTER",
];

/// Small words that ask for what stands beside them.
#[rustfmt::skip]
pub(super) const WISHES: &[&str] = &[
    "please", "pls", "plz", "paki", "pakiusap", "can", "could", "would", "i'd", "want", "wanna",
    "need", "needs", "should", "must", "get", "gotta", "gonna", "gusto", "gustong", "sana", "dapat",
    "kailangan", "kailangang", "pwede", "pwedeng", "puwede", "puwedeng", "lets", "let's",
];

/// Small words that tell how something is, and a video that has something.
#[rustfmt::skip]
pub(super) const TELLS: &[&str] = &[
    "is", "are", "r", "im", "i'm", "its", "it's", "theres", "there's", "thats", "that's", "have",
    "may", "andyan", "nandyan", "yata",
];

/// How something is, in the words people also ask for it with. "Malakas yung music" does not want
/// it louder.
#[rustfmt::skip]
pub(super) const STATES: &[&str] = &[
    "big", "large", "huge", "small", "tiny", "short", "loud", "quiet", "soft", "calm", "dark",
    "bright", "warm", "cold", "slow", "fast", "sharp", "tight", "blurry", "clear", "clean", "malaki",
    "maliit", "maikli", "malakas", "tahimik", "madilim", "maliwanag", "mainit", "malamig",
    "mabagal", "mabilis", "makulay", "matingkad", "malabo", "malinaw", "malinis", "malalim",
    "matinis",
];

/// How something is that nobody wants it to be, so that telling it asks to mend it.
#[rustfmt::skip]
pub(super) const FAULTS: &[&str] = &[
    "shaky", "wobbly", "maalog", "magalaw", "nanginginig", "noisy", "maingay", "mahina", "maputla",
    "namumutla",
];

/// Meanings that say how something is or should be. "Too" before one of them asks for less of it.
#[rustfmt::skip]
pub(super) const QUALITIES: &[&str] = &[
    "BIG", "SMALL", "SHORT", "TIGHT", "SLOW", "FAST", "CALM", "CLEAN", "MINIMAL", "WORDPOP",
    "CINEMATIC", "LOUDER", "QUIETER", "LOWER", "FAINT", "CLEARER", "BRIGHT", "DARK", "WARM", "COOL",
    "VIVID", "DULL", "HAPPY",
    "CONTRAST", "SHARP", "VINTAGE", "NOIR", "PASTEL", "FADED", "MOODY", "ROSY", "PEACH", "MINT",
    "ARCTIC", "GLITCH", "GRAIN", "GLOW", "FLICKER", "MOSAIC", "NEON", "DUST", "ROBOT", "DEEP",
    "HIGHVOICE", "ECHO",
];

/// Openers of a longer form that says something is wrong: "too dark", "ang liit", "can't hear".
#[rustfmt::skip]
pub(super) const COMPLAINS: &[&str] = &[
    "too", "way", "so", "super", "there", "ang", "sobrang", "masyadong", "medyo", "can't", "cant",
    "can", "hard", "hindi", "di", "looks", "less", "not", "it's", "its", "is", "are", "malakas",
];

/// What stands before one certain thing in Tagalog, and after what is told about it.
#[rustfmt::skip]
pub(super) const DEFINITE: &[&str] = &[
    "yung", "'yung", "iyong", "ung", "yun", "yon", "ang", "itong", "etong", "tong",
];

/// Small Tagalog words that may stand between others and change nothing.
#[rustfmt::skip]
pub(super) const SOFTENERS: &[&str] = &[
    "ko", "namin", "natin", "niya", "nila", "na", "naman", "nga", "pala", "po", "lang", "pa", "din",
    "rin", "talaga", "kasi",
];

/// What people start a sentence with before they say what they want.
#[rustfmt::skip]
pub(super) const OPENERS: &[&str] = &["hey", "hi", "ok", "okay", "so", "and", "also", "then", ","];

/// A request with one of these asks for less, more or something else than the words around it.
#[rustfmt::skip]
pub(super) const REFUSED: &[&str] = &[
    "not", "don't", "dont", "without", "except", "but", "unless", "instead", "never", "no", "huwag",
    "wag", "hindi", "maliban", "walang", "wala", "pero", "if", "kung", "undo", "didn't",
    "shouldn't",
];

/// What follows one of these is a request of its own, says how far the one before it goes, or takes
/// something out of it.
#[rustfmt::skip]
pub(super) const BUTS: &[&str] = &["but", "pero", "kaso", "though", "yet"];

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
    ("portrait", "9:16"),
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
    ("fit tiktok", "9:16"),
    ("fit for tiktok", "9:16"),
    ("fit reels", "9:16"),
    ("fit shorts", "9:16"),
    ("fit youtube", "16:9"),
    ("fit the feed", "4:5"),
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
    ("itaas na kaliwa", "top_left"),
    ("itaas na kanan", "top_right"),
    ("ibaba na kaliwa", "bottom_left"),
    ("ibaba na kanan", "bottom_right"),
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
    "pag sinabi ko na ung", "pag sinabi ko na yung", "pag sinabi ko na ang", "pag sinabi ko yung",
    "pag sinabi ko ang", "pag sinabi ko ung", "yung salitang", "ang salitang", "sinabi kong", "nung sinabi ko", "nung sinabi kong",
    "yung part na sinabi kong", "yung part na sinasabi kong", "the part i say", "the parts i say",
    "every time i say", "everytime i say", "whenever i say", "tuwing sinasabi ko",
    "tuwing sinasabi kong",
];

/// Questions that are a title when they stand right behind the word: "add a title what is gold?".
#[rustfmt::skip]
pub(super) const ASKED: &[&str] = &[
    "what", "whats", "what's", "why", "how", "who", "is", "are", "do", "does", "did", "ano", "bakit",
    "paano", "sino",
];

/// What stands behind "a title" is about it, not in it, when it begins like this.
#[rustfmt::skip]
pub(super) const DESCRIBES: &[&str] = &[
    "for", "about", "on", "in", "at", "to", "that", "thats", "that's", "with", "which", "explaining",
    "saying", "of", "from", "where", "when", "while", "as", "like", "every", "each", "over", "under",
    "near", "beside", "by", "so", "because", "if", "and", "or", "here", "there", "now", "please",
    "pls", "again", "too", "also", "using", "style", "font", "color", "animation", "sequence",
    "effect", "sa", "ng", "na", "nang", "para", "tungkol", "kapag", "pag", "habang", "bawat", "kada",
    "kasi", "dito", "po", "mo", "naman", "ulit", "should", "must", "needs", "has", "looks", ":", ",",
];

/// What people begin with to give a text other words: "change the title to …".
#[rustfmt::skip]
pub(super) const REWRITES: &[&str] = &[
    "change", "replace", "rename", "update", "rewrite", "edit", "turn", "palitan", "baguhin",
    "ibahin", "pakipalitan",
];

/// What a text can be changed to besides other words: a look, a language, something nobody named.
#[rustfmt::skip]
pub(super) const NO_WORDS: &[&str] = &[
    "uppercase", "lowercase", "caps", "italic", "italics", "underlined", "transparent", "tagalog",
    "english", "filipino", "taglish", "spanish", "something", "anything", "another", "different",
    "else", "be", "look", "match", "fit", "follow", "catchier", "funnier", "better",
];

/// How a line that asks people to do something begins, on an end card.
#[rustfmt::skip]
pub(super) const CALLS: &[&str] = &[
    "follow", "subscribe", "like", "comment", "share", "order", "shop", "buy", "book", "call",
    "visit", "message", "dm", "join", "thanks", "thank", "see", "salamat",
];

/// Stickers people ask for by name alone. Of other things they may want a picture.
#[rustfmt::skip]
pub(super) const SIGNS: &[&str] = &[
    "arrow", "arrows", "heart", "hearts", "circle", "underline", "check mark", "checkmark",
    "question mark", "exclamation mark", "puso", "palaso", "subscribe button", "follow button",
];

/// Words that lead into text for the screen.
#[rustfmt::skip]
pub(super) const WRITTEN: &[&str] = &[
    "that says", "saying", "which says", "with the text", "with the words", "with text",
    "that reads", "say", "says", "reading", "na nagsasabing", "na may nakasulat na",
    "na nakasulat ay", ":", "called", "titled", "the year", "taon na",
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

/// Which clip: "the second clip". 0 is the last one.
#[rustfmt::skip]
pub(super) const NTH: &[(&str, usize)] = &[
    ("first", 1),
    ("1st", 1),
    ("unang", 1),
    ("second", 2),
    ("2nd", 2),
    ("pangalawang", 2),
    ("ikalawang", 2),
    ("third", 3),
    ("3rd", 3),
    ("pangatlong", 3),
    ("ikatlong", 3),
    ("fourth", 4),
    ("4th", 4),
    ("fifth", 5),
    ("5th", 5),
    ("last", 0),
    ("final", 0),
    ("huling", 0),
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
