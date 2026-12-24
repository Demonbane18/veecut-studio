//! What the words of a video are about that a picture can show. English and Taglish, by word lists
//! and by where a word stands in its sentence: no model, and nothing leaves the computer.
//!
//! Everyday things are in [`THINGS`], with what to search for, because the word itself is often a
//! poor search ("keys" finds keyboards) and picture sites know no Tagalog. Other words count when
//! they are names, or stand where a noun stands and do not look like a verb, a time or an amount.

/// What a video is about, for its colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Topic {
    Home,
    Money,
    Tech,
    Sky,
    Nature,
    Food,
    Body,
    People,
    Work,
}

/// What people say, what to search for, and an article.
type Thing = (&'static str, &'static str, &'static str);

/// Words people say, in English then Tagalog, what to search for, and the article of the English
/// Wikipedia whose first picture shows it, if there is one: each was looked at in December 2026.
/// The first word names it.
#[rustfmt::skip]
const THINGS: &[(Topic, &[Thing])] = &[
    (Topic::Home, &[
        ("keys key susi", "key ring", "Key (lock)"),
        ("wallet wallets pitaka", "leather wallet", "Wallet"),
        ("bag bags backpack purse", "backpack", "Backpack"),
        ("door doors doorway pinto", "wooden door", ""),
        ("window windows bintana", "house window", ""),
        ("bowl bowls mangkok", "empty bowl", ""),
        ("bed beds bedroom kama kwarto", "bedroom", "Pillow"),
        ("pillow pillows unan", "pillow", "Pillow"),
        ("house houses home bahay tahanan", "house", ""),
        ("kitchen kusina", "kitchen", "Kitchen"),
        ("bathroom shower banyo", "bathroom", ""),
        ("table tables mesa lamesa", "wooden table", "Dining table"),
        ("chair chairs sofa couch upuan", "chair", "Chair"),
        ("clock alarm orasan relo", "alarm clock", "Alarm clock"),
        ("clothes shirt shirts laundry damit labada", "clothes", "Laundry"),
        ("shoes sneakers sapatos", "shoes", "Shoe"),
        ("garbage trash basura", "garbage bin", "Waste container"),
        ("lamp ilaw", "lamp", "Light fixture"),
        ("broom walis", "broom", "Broom"),
        ("umbrella payong", "umbrella", "Umbrella"),
        ("refrigerator fridge ref pridyeder", "open refrigerator", "Refrigerator"),
        ("bentilador", "electric fan", "Electric fan"),
        ("aircon", "air conditioner", "Air conditioning"),
        ("slippers tsinelas", "slippers", "Slipper"),
        ("gift gifts regalo", "wrapped gift", "Gift"),
    ]),
    (Topic::Money, &[
        ("money cash pera salapi bayad gastos kita sweldo sahod", "cash money", "Cash"),
        ("peso pesos piso ₱", "philippine peso banknote", "Philippine peso"),
        ("dollar dollars $", "dollar bills", "United States one-hundred-dollar bill"),
        ("coin coins barya sukli", "coins", "Coin"),
        ("savings piggy alkansya ipon mag-ipon nag-iipon makaipon makapag-ipon pag-iipon", "piggy bank", "Piggy bank"),
        ("bank banks bangko", "bank building", "Bank"),
        ("credit utang", "credit card", "Credit card"),
        ("gold ginto", "gold bars", "Gold bar"),
        ("market palengke merkado", "street market", "Street market"),
        ("shop store stores tindahan sari-sari negosyo", "small shop", "Sari-sari store"),
        ("groceries grocery supermarket", "supermarket", "Supermarket"),
        ("receipt receipts resibo", "receipt", ""),
        ("calculator calculators budget badyet", "calculator", "Calculator"),
    ]),
    (Topic::Tech, &[
        ("phone phones cellphone smartphone smartphones iphone selpon telepono", "smartphone", "Smartphone"),
        ("laptop laptops", "laptop", "MacBook Air"),
        ("computer computers pc kompyuter", "computer", "Personal computer"),
        ("keyboard keyboards", "computer keyboard", "Computer keyboard"),
        ("earphones earphone earbuds headphones headset", "earphones", "Headphones"),
        ("charger chargers cable", "phone charger", "Battery charger"),
        ("battery batteries baterya", "battery", "Electric battery"),
        ("camera cameras kamera", "camera", "Digital camera"),
        ("microphone mic mikropono", "microphone", "Microphone"),
        ("television tv telebisyon", "television", "Television set"),
        ("robot robots", "robot", "Robot"),
        ("wifi router internet", "wifi router", "Wireless router"),
        ("server servers", "server room", "Server room"),
        ("electricity kuryente", "power lines", "Overhead power line"),
    ]),
    (Topic::Sky, &[
        ("moon", "moon", "Moon"),
        ("stars bituin", "starry sky", "Night sky"),
        ("planet planets planeta", "planet", "Planet"),
        ("rocket rockets", "rocket launch", "Rocket"),
        ("astronaut astronauts", "astronaut", "Astronaut"),
        ("satellite satellites", "satellite", "Satellite"),
        ("telescope telescopes teleskopyo", "telescope", "Telescope"),
        ("galaxy galaxies", "galaxy", "Galaxy"),
        ("asteroid asteroids", "asteroid", "Asteroid"),
        ("spacecraft", "spacecraft", "Spacecraft"),
        ("sleep sleeping tulog matulog natutulog", "sleeping person", "Nap"),
    ]),
    (Topic::Nature, &[
        ("ocean oceans sea waves dagat alon", "ocean waves", "Wind wave"),
        ("beach beaches", "beach", "Beach"),
        ("mountain mountains bundok", "mountain", "Mountain"),
        ("volcano volcanoes bulkan", "volcano", "Volcano"),
        ("river rivers ilog", "river", "River"),
        ("rain ulan", "rain", "Rain"),
        ("storm storms typhoon bagyo", "typhoon", "Typhoon"),
        ("flood floods baha", "flood street", "Flood"),
        ("tree trees punongkahoy", "tree", "Tree"),
        ("forest forests gubat", "forest", "Forest"),
        ("plant plants halaman tanim", "potted plant", "Houseplant"),
        ("flower flowers bulaklak", "flowers", "Flower"),
        ("farm farmer farmers bukid magsasaka", "rice farmer", "Paddy field"),
        ("island islands isla", "island", "Island"),
        ("fire apoy", "fire flames", "Fire"),
        ("sunrise sunset", "sunset", "Sunset"),
        ("dog dogs aso", "dog", "Dog"),
        ("cat cats pusa", "cat", "Cat"),
        ("bird birds ibon", "bird", "Bird"),
        ("animal animals hayop", "animals", ""),
    ]),
    (Topic::Food, &[
        ("food pagkain ulam meal meals", "plate of food", "Food"),
        ("rice kanin bigas", "bowl of rice", "Cooked rice"),
        ("coffee kape", "coffee cup", "Coffee"),
        ("tea tsaa", "tea cup", "Tea"),
        ("water tubig", "glass of water", "Drinking water"),
        ("milk gatas", "milk glass", "Milk"),
        ("bread tinapay pandesal", "bread", "Bread"),
        ("egg eggs itlog", "eggs", "Egg as food"),
        ("chicken manok", "chicken dish", "Fried chicken"),
        ("fish isda", "fish", "Fish as food"),
        ("meat karne pork baboy beef", "meat", "Meat"),
        ("vegetable vegetables gulay", "vegetables", "Vegetable"),
        ("fruit fruits prutas", "fruit", "Fruit"),
        ("mango mangoes mangga", "mango", "Mango"),
        ("banana bananas saging", "banana", "Banana"),
        ("sugar asukal", "sugar", "Sugar"),
        ("salt asin", "salt", ""),
        ("breakfast almusal", "breakfast", "Breakfast"),
        ("restaurant restaurants karinderya", "restaurant", "Restaurant"),
        ("recipe luto magluto nagluluto", "cooking pan", "Cooking"),
    ]),
    (Topic::Body, &[
        ("brain brains utak", "human brain", "Human brain"),
        ("eyes mata", "eyes close up", "Human eye"),
        ("hands kamay", "hands", "Hand"),
        ("teeth ngipin toothbrush sipilyo", "toothbrush", "Toothbrush"),
        ("skin balat", "skin care", "Human skin"),
        ("hair buhok", "hair", ""),
        ("gym exercise ehersisyo workout", "gym exercise", "Gym"),
        ("running jogging takbo", "running shoes", "Running"),
        ("doctor doctors doktor", "doctor", "Stethoscope"),
        ("nurse nurses nars", "nurse", "Nursing"),
        ("hospital hospitals ospital", "hospital", "Hospital"),
        ("medicine medicines pills gamot", "medicine pills", "Tablet (pharmacy)"),
        ("blood dugo", "blood test", "Blood test"),
    ]),
    (Topic::People, &[
        ("family pamilya", "family", ""),
        ("children child kids bata anak", "children playing", "Child"),
        ("baby sanggol", "baby", "Infant"),
        ("mother mom nanay", "mother and child", ""),
        ("father dad tatay", "father and child", "Father"),
        ("friends barkada kaibigan", "friends", ""),
        ("crowd", "crowd of people", "Crowd"),
        ("wedding kasal", "wedding", "Wedding"),
        ("church simbahan", "church", "Church (building)"),
        ("birthday kaarawan", "birthday cake", "Birthday cake"),
        ("concert konsiyerto", "concert", "Concert"),
    ]),
    (Topic::Work, &[
        ("book books libro aklat", "books", "Bookcase"),
        ("notebook notes kuwaderno notbuk", "notebook", "Notebook"),
        ("paper papers papel", "paper", "Paper"),
        ("pen pens bolpen ballpen", "pen", "Pen"),
        ("pencil pencils lapis", "pencil", "Pencil"),
        ("list checklist listahan", "checklist", "Checklist"),
        ("calendar kalendaryo", "calendar", ""),
        ("school schools paaralan eskwela", "classroom", "Classroom"),
        ("teacher teachers guro titser", "teacher classroom", "Teacher"),
        ("student students estudyante", "students", "Student"),
        ("office offices opisina trabaho", "office desk", "Cubicle"),
        ("desk desks", "office desk", ""),
        ("meeting meetings pulong", "business meeting", "Meeting"),
        ("factory factories pabrika", "factory", "Factory"),
        ("car cars kotse sasakyan", "car", "Car"),
        ("jeepney jeepneys jeep dyip", "jeepney", "Jeepney"),
        ("bus buses", "bus", "Bus"),
        ("motorcycle motorcycles motorsiklo motor", "motorcycle", "Motorcycle"),
        ("bicycle bike bikes bisikleta", "bicycle", "Bicycle"),
        ("traffic trapik", "traffic jam", "Traffic congestion"),
        ("road roads street kalsada kalye", "street", "Street"),
        ("airplane plane planes eroplano", "airplane", "Airplane"),
        ("airport", "airport", "Airport terminal"),
        ("train trains tren", "train", "Train"),
        ("ship ships boat boats barko bangka", "ship", "Ship"),
        ("map maps mapa", "paper map", "Map"),
        ("city cities lungsod siyudad", "city skyline", "Skyline"),
        ("bridge bridges tulay", "bridge", "Bridge"),
        ("building buildings gusali", "building", "High-rise building"),
    ]),
];

/// Words of time and amount: nothing to see, and the first thing a search would find is a clock.
const TIMES: &str = "second seconds minute minutes hour hours day days week weeks weekend month \
    months year years decade decades century centuries morning noon afternoon evening night nights \
    midnight tonight tomorrow yesterday today date dates moment moments while age ages \
    january february march april may june july august september october november december \
    monday tuesday wednesday thursday friday saturday sunday \
    zero one two three four five six seven eight nine ten eleven twelve twenty thirty forty fifty \
    sixty seventy eighty ninety hundred hundreds thousand thousands million millions billion \
    billions trillion percent half quarter double triple dozen dozens couple pair number numbers \
    amount amounts total rate rates size sizes length height weight speed degrees inches feet miles \
    meters kilometers grams kilos pounds \
    oras minuto segundo araw araw-araw linggo buwan taon gabi gabi-gabi umaga tanghali hapon bukas \
    kahapon ngayon mamaya kanina isa dalawa tatlo apat lima anim pito walo siyam sampu daan libo \
    milyon porsyento kalahati una pangalawa pangatlo";

/// What people do, and words that say how or how much. They stand where a noun could.
const DOINGS: &str = "save try put spend charge waste start stop open close push pull read write \
    watch listen click tap share follow subscribe comment like post check add remove change fix \
    build buy sell sold pay paid cost costs send sent leave left live lives lose lost learn learned \
    teach use play played run runs walk walked stand sit eat drink cook wash clean grow grew break \
    broke fall fell rise raise raises cut hold hit hits throw catch pick choose plan plans hope \
    wish love hate enjoy travel ride drive drove fly wait stay reach reached become set sets gave \
    lead leads led meet met join pass meant hear heard speak spoke ask answer notice remember \
    forget believe understand explain include includes happen create creates design improve \
    increase reduce avoid protect support serve control cause causes affect repeat focus focused \
    study respond responds arrive arrived descent depends matter matters last lasts step steps \
    face faces get gets got getting imagine welcome cannot save saved search orbit land lands \
    important only main actual entire full empty early late easy hard simple free real true false \
    new old big large tiny long short high low deep wide near far fast slow hot cold warm cool \
    young rich poor strong weak smart bright brightest dark clear ready happy sad busy quiet loud \
    clean dirty heavy light front side edge middle center corner top bottom inside outside \
    detail details form forms level levels line lines word words name names question questions \
    problem problems reason result results outcome effect effects change changes challenge \
    challenges chance goal goals habit habits trick tricks tip tips secret secrets rule rules \
    mistake mistakes difference example examples story stories history news information data \
    science nature culture language energy power force forces pressure gravity temperature \
    surface region regions environment space place places spot area areas world country countries \
    life death truth mind memory memories dream dreams feeling feelings fear hope luck success \
    failure quality value process system systems method project projects program mission \
    performance opportunity category categories slew disk video videos content channel \
    episode topic series account accounts order access more less same much many most least \
    everything everyone nobody someone together alone away here there then once twice again \
    sample walls prints before below after above down along during without within against toward \
    else ever yet too sudden suddenly bunch kinds sorts fine harsh future object objects errors \
    error dramatic propagate board idea ideas south north east west lunar head heads track tracks team teams";

/// Words that come before a noun and say little of it.
const PLAIN: &str = "huge big small large tiny little new old young great whole different other \
    several many few more most two three four five six seven eight nine ten first last next same \
    real own good bad best nice beautiful favorite red blue green yellow black white";

/// Words after which a noun comes.
const BEFORE_NOUN: &str = "a an the this that these those my your our his her their its each every \
    some any no another of in on at by from with into under over near between through across \
    around behind among for about beside inside onto \
    ang ng sa mga yung 'yung na isang si ni kay nang bagong";

/// Words after which a verb comes, or that take one's place.
const BEFORE_VERB: &str = "i you we they he she it who to can will would could should must may \
    might let's lets don't doesn't didn't won't can't not never always please just and-then \
    mag nag i-";

/// Words that follow a verb and seldom a noun: "put one", "charge your", "save this".
const AFTER_VERB: &str =
    "a an the this that these those my your our his her their its me him them us it";

/// Tagalog words nearly every Taglish sentence has.
const TAGALOG: &str = "ang ng sa mga na mo ko ka ba lang yung 'yung hindi huwag wag para kasi pero \
    kung ay si ni natin namin niyo nila siya sila kami tayo ito eto iyan yan iyon po rin din naman \
    pa may mayroon meron wala";

fn listed(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|known| known == word)
}

/// `word` in small letters without the marks around it. A hyphen or apostrophe inside stays.
fn bare(word: &str) -> String {
    let inside = |c: char| !c.is_alphanumeric() && c != '₱' && c != '$';
    word.trim_matches(inside).replace('’', "'").to_lowercase()
}

/// Whether a sentence or a phrase ends with this word.
fn stops(word: &str) -> bool {
    word.ends_with([',', '.', '?', '!', ':', ';', '…', ')', '"', '”'])
}

fn ends_sentence(word: &str) -> bool {
    let word = word.trim_end_matches(['"', '”', ')']);
    word.ends_with(['.', '?', '!', ':', '…'])
}

/// The one of "keys", for comparing words.
pub(super) fn singular(word: &str) -> &str {
    let stem = |end: &str| word.strip_suffix(end).filter(|stem| stem.len() >= 3);
    match word {
        _ if word.ends_with("ss") => word,
        _ if ["shes", "ches", "xes", "sses"]
            .iter()
            .any(|end| word.ends_with(end)) =>
        {
            stem("es").unwrap_or(word)
        }
        _ => stem("s").unwrap_or(word),
    }
}

/// The everyday thing a word names. "perang" is "pera" with the little word "na" on it.
fn thing(word: &str) -> Option<(Topic, Thing)> {
    let find = |word: &str| {
        THINGS.iter().find_map(|(topic, rows)| {
            let row = rows.iter().find(|(said, ..)| listed(said, word))?;
            Some((*topic, *row))
        })
    };
    let linked = word
        .strip_suffix("ng")
        .filter(|stem| stem.len() > 3 && stem.ends_with(['a', 'e', 'i', 'o', 'u']));
    let sign = word.chars().next().filter(|c| "₱$".contains(*c));
    find(word)
        .or_else(|| find(linked?))
        .or_else(|| sign.and_then(|sign| find(sign.encode_utf8(&mut [0; 4]))))
}

/// Something a picture can show, where it is said.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Subject {
    /// Which of the words names it.
    pub word: usize,
    /// How sure it is that a picture of it can be found; higher comes first.
    pub score: u8,
    /// The Wikipedia article about it, where that is sure to be about the same thing.
    pub article: Option<String>,
    /// What to search for, best first: one or two tries.
    pub tries: Vec<Query>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Query {
    pub ask: String,
    /// The title of a picture has to have one of these words. None: the words of `ask`.
    pub names: Vec<String>,
    /// Something of every day, which the archives of NASA have no pictures of.
    pub everyday: bool,
}

impl Query {
    fn plain(ask: String) -> Self {
        Self {
            ask,
            names: Vec::new(),
            everyday: false,
        }
    }
}

impl Subject {
    /// What it is called, in English.
    pub fn name(&self) -> &str {
        self.tries.last().map_or("", |query| query.ask.as_str())
    }
}

/// Something other than an everyday thing is this good at the most and at the least.
const NAME: u8 = 8;
const NOUN: u8 = 5;

/// What is said that a picture can show, in the order it is said.
pub(crate) fn subjects(words: &[&str]) -> Vec<Subject> {
    let said: Vec<String> = words.iter().map(|word| bare(word)).collect();
    let tagalog = said.iter().filter(|word| listed(TAGALOG, word)).count() * 12 > said.len();
    let names = names(words, &said);
    // What keeps coming back says what a plain word is about: the boulders of Bennu, the craters of
    // the moon.
    let returns = (0..words.len()).filter(|i| {
        let far = thing(&said[*i]).is_some_and(|(topic, _)| topic == Topic::Sky);
        far || names.iter().any(|(at, _)| at == i)
    });
    let anchor = (returns.clone())
        .map(|i| {
            (
                returns
                    .clone()
                    .filter(|other| said[*other] == said[i])
                    .count(),
                i,
            )
        })
        .filter(|(times, _)| *times >= 2)
        .min_by_key(|(times, i)| (std::cmp::Reverse(*times), *i))
        .map(|(_, i)| said[i].as_str());
    let mut found: Vec<Subject> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let next = i + 1;
        let name = names.iter().find(|(at, _)| *at == i).map(|(_, name)| name);
        let known = thing(&said[i]).filter(|_| !acts(words, &said, i));
        // "GOLD" is a mission, "Gold" is gold.
        if let Some((topic, (all, ask, article))) =
            known.filter(|_| name.is_none() || !capitals(words[i]))
        {
            let own = all.split(' ').next().unwrap_or(ask);
            let names = (all.split(' '))
                .chain(ask.split(' ').last())
                .filter(|word| word.chars().count() > 1)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let query = |ask: &str| Query {
                ask: ask.into(),
                names: names.clone(),
                everyday: topic != Topic::Sky,
            };
            let own = Some(own).filter(|own| *own != ask);
            // Which one it is: a geomagnetic storm looks like no other storm.
            let which = i.checked_sub(1).filter(|&before| {
                !stops(words[before])
                    && thing(&said[before]).is_none()
                    && (!tagalog || foreign(&said[before]))
                    && says_which(&said[before])
            });
            found.push(Subject {
                word: i,
                score: 10,
                article: (which.is_none() && !article.is_empty()).then(|| article.into()),
                tries: match which {
                    Some(which) => vec![Query::plain(format!("{} {}", said[which], said[i]))],
                    None => [Some(ask), own].into_iter().flatten().map(query).collect(),
                },
            });
        } else if let Some(name) = name {
            // "Kennedy Space Center" and "Lunar Reconnaissance Orbiter" are one name each.
            let capital = |at: usize| words[at].starts_with(char::is_uppercase);
            let (mut first, mut last) = (i, i);
            let number = |at: usize| said[at].parse::<u8>().is_ok();
            while last + 1 < words.len()
                && !stops(words[last])
                && (capital(last + 1) || number(last + 1))
            {
                last += 1;
            }
            while first > 1
                && !stops(words[first - 1])
                && capital(first - 1)
                && !ends_sentence(words[first - 2])
            {
                first -= 1;
            }
            let whole = said[first..=last].join(" ");
            let query = |ask: &str| Query::plain(ask.into());
            let mut tries = vec![query(&whole)];
            tries.extend((whole != *name).then(|| query(name)));
            found.push(Subject {
                word: i,
                score: NAME,
                // "Mercury" alone is a planet, a metal or a god.
                article: (last > first).then(|| {
                    let name = words[first..=last].iter();
                    let name = name.map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()));
                    name.collect::<Vec<_>>().join(" ")
                }),
                tries,
            });
            i = last;
        } else if (!tagalog || foreign(&said[i])) && noun(words, &said, i) {
            // "landing site", "plasma bubbles": the last word is what it is.
            let pair = !stops(words[i])
                && next < words.len()
                && thing(&said[next]).is_none()
                && names.iter().all(|(at, _)| *at != next)
                && looks_like_noun(&said[next]);
            let last = if pair { next } else { i };
            // "landing site", "geomagnetic field"
            let first = match i.checked_sub(1) {
                Some(before) if !stops(words[before]) && says_which(&said[before]) => before,
                _ => i,
            };
            let own = said[first..=last].join(" ");
            let about = anchor.map(|name| Query::plain(format!("{name} {own}")));
            found.push(Subject {
                word: i,
                score: NOUN + u8::from(pair) + u8::from(anchor.is_some()),
                article: None,
                tries: about.into_iter().chain([Query::plain(own)]).collect(),
            });
            i = last;
        }
        i += 1;
    }
    found
}

/// What the whole of it is about, by the things that are named.
pub(crate) fn topic(words: &[&str]) -> Option<Topic> {
    let mut times: Vec<(Topic, usize)> = Vec::new();
    for (topic, _) in words.iter().filter_map(|word| thing(&bare(word))) {
        match times.iter_mut().find(|(known, _)| *known == topic) {
            Some((_, times)) => *times += 1,
            None => times.push((topic, 1)),
        }
    }
    // The first of equals: a video says early what it is about.
    let most = times.iter().map(|(_, times)| *times).max()?;
    let found = times.iter().find(|(_, times)| *times == most)?;
    Some(found.0)
}

/// Names and short forms by their capital letters, where a sentence does not give everybody one.
fn names(words: &[&str], said: &[String]) -> Vec<(usize, String)> {
    let shouted = words.iter().filter(|word| capitals(word)).count() * 4 > words.len();
    let own = |i: usize| {
        let name = &said[i];
        let starts = i == 0 || ends_sentence(words[i - 1]);
        let capital = words[i]
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .starts_with(char::is_uppercase);
        let letters = name.chars().filter(|c| c.is_alphabetic()).count();
        letters >= 3
            && !name.contains('\'')
            && !shouted
            && (capital && !starts || capitals(words[i]))
            && !listed(TIMES, name)
            && !listed(DOINGS, name)
            && !listed(BEFORE_NOUN, name)
            && !listed(TAGALOG, name)
            && !super::documentary::filler(name)
    };
    let mut found: Vec<(usize, String)> = (0..words.len())
        .filter(|&i| own(i))
        .map(|i| (i, said[i].clone()))
        .collect();
    // At the start of a sentence it counts when it is a name elsewhere.
    let known: Vec<String> = found.iter().map(|(_, name)| name.clone()).collect();
    for (i, word) in said.iter().enumerate() {
        let capital = words[i].starts_with(char::is_uppercase);
        if capital && known.contains(word) && found.iter().all(|(at, _)| *at != i) {
            found.push((i, word.clone()));
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found
}

/// "NASA", "OSIRIS-REx".
fn capitals(word: &str) -> bool {
    let letters = || word.chars().filter(|c| c.is_alphabetic());
    letters().count() >= 3
        && letters().filter(|c| c.is_uppercase()).count() * 4 > letters().count() * 3
}

/// Whether a word is what somebody does: "I book a flight", "Phone your mother".
fn acts(words: &[&str], said: &[String], i: usize) -> bool {
    let before = i.checked_sub(1).filter(|&before| !stops(words[before]));
    let before = before.map(|before| said[before].as_str());
    let after = said.get(i + 1).filter(|_| !stops(words[i]));
    if before.is_some_and(|word| listed(BEFORE_NOUN, word)) {
        return false;
    }
    before.is_some_and(|word| listed(BEFORE_VERB, word))
        && after.is_some_and(|word| listed(AFTER_VERB, word))
        || before.is_none() && after.is_some_and(|word| listed(AFTER_VERB, word))
}

/// Whether a word is spelled as Tagalog never is, so that it is an English word in Taglish.
fn foreign(word: &str) -> bool {
    let letters: Vec<char> = word.chars().collect();
    let double = |c: char| "bcdfgklmprst".contains(c);
    word.contains(['c', 'f', 'j', 'q', 'v', 'x', 'z'])
        || ["sh", "th", "ee", "oo", "ea", "ou"]
            .iter()
            .any(|part| word.contains(part))
        || letters
            .windows(2)
            .any(|pair| pair[0] == pair[1] && double(pair[0]))
}

/// Whether a word tells one thing from another of its kind: "landing" site, "plasma" bubbles.
fn says_which(word: &str) -> bool {
    word.chars().count() >= 5
        && word.chars().all(char::is_alphabetic)
        && !word.ends_with("ly")
        && !word.ends_with("ed")
        && !super::documentary::filler(word)
        && ![
            TIMES,
            DOINGS,
            PLAIN,
            BEFORE_NOUN,
            BEFORE_VERB,
            AFTER_VERB,
            TAGALOG,
        ]
        .iter()
        .any(|list| listed(list, word))
}

/// A noun by its looks: not a time, an amount, a verb or an idea nobody can take a picture of.
fn looks_like_noun(word: &str) -> bool {
    let ends = |list: &[&str]| list.iter().any(|end| word.ends_with(end));
    word.chars().count() >= 4
        && word.chars().all(char::is_alphabetic)
        && !super::documentary::filler(word)
        && !listed(TIMES, word)
        && !listed(DOINGS, word)
        && !listed(PLAIN, word)
        && !listed(BEFORE_NOUN, word)
        && !listed(BEFORE_VERB, word)
        && !ends(&[
            "ly", "al", "tic", "ing", "ed", "tion", "tions", "sion", "ness", "ment", "ments",
            "ity", "ities", "ence", "ance", "ism", "able", "ible", "ous", "ful", "less", "ive",
            "ical", "ize", "ise", "est", "ier", "ship", "nces",
        ])
}

/// Whether a word that is in no list stands where a noun stands.
fn noun(words: &[&str], said: &[String], i: usize) -> bool {
    if !looks_like_noun(&said[i]) || acts(words, said, i) {
        return false;
    }
    let before = i.checked_sub(1).filter(|&before| !stops(words[before]));
    let Some(before) = before else {
        // "Volcanoes are", but not "Imagine that".
        let after = said.get(i + 1).map(String::as_str);
        return said[i].ends_with('s')
            && matches!(after, Some("are" | "were" | "have" | "can" | "will"));
    };
    // "They carried spears."
    if said[before].ends_with("ed") && said[i].ends_with('s') {
        return true;
    }
    let near = |at: usize| listed(BEFORE_NOUN, &said[at]);
    // With one word in between: "the hidden village", "by huge boulders".
    let between = |at: usize| {
        at > 0
            && !stops(words[at - 1])
            && !listed(BEFORE_VERB, &said[at])
            && !words[at].starts_with(char::is_uppercase)
            && near(at - 1)
    };
    near(before) || listed(PLAIN, &said[before]) || between(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN: &str = "Most people waste 40 minutes a day looking for things. Here is the fix. \
        First, put one bowl by the door. Keys, wallet, earphones, always there. Second, charge \
        your phone in the same spot every night. Third, before bed, spend 2 minutes putting things \
        back. That is 243 hours a year you get back. Save this and try it tonight.";
    const TL: &str = "Alam mo ba na ₱50 lang ang kailangan para makapagsimula kang mag-ipon? Eto \
        ang gagawin mo. Una, magtabi ka ng ₱50 kada araw, parang bayad mo na sa sarili mo. \
        Pangalawa, ilagay mo sa hiwalay na bank account para hindi mo magalaw. Pangatlo, huwag \
        mong i-check araw-araw. After one year, may ₱18,250 ka na. Follow for more tipid tips!";

    /// The word and the first thing to search for.
    fn asks(text: &str) -> Vec<(String, String)> {
        let words: Vec<&str> = text.split_whitespace().collect();
        subjects(&words)
            .into_iter()
            .map(|s| (bare(words[s.word]), s.tries[0].ask.clone()))
            .collect()
    }

    fn said(text: &str) -> Vec<String> {
        asks(text).into_iter().map(|(word, _)| word).collect()
    }

    #[test]
    fn a_script_is_searched_for_its_things_and_not_for_its_minutes() {
        assert_eq!(
            said(EN),
            [
                "bowl",
                "door",
                "keys",
                "wallet",
                "earphones",
                "phone",
                "bed"
            ]
        );
        let words: Vec<&str> = EN.split_whitespace().collect();
        assert_eq!(topic(&words), Some(Topic::Home));
        for subject in subjects(&words) {
            assert!((1..=3).contains(&subject.tries.len()));
        }
    }

    #[test]
    fn taglish_is_searched_in_english_and_its_verbs_are_left_out() {
        let asks = asks(TL);
        let of = |word: &str| {
            asks.iter()
                .find(|(said, _)| said == word)
                .map(|a| a.1.as_str())
        };
        assert_eq!(of("₱50"), Some("philippine peso banknote"));
        assert_eq!(of("mag-ipon"), Some("piggy bank"));
        assert_eq!(of("bayad"), Some("cash money"));
        assert_eq!(of("bank"), Some("bank building"));
        assert_eq!(asks.len(), 6, "{asks:?}");
        let words: Vec<&str> = TL.split_whitespace().collect();
        assert_eq!(topic(&words), Some(Topic::Money));
        // The little words hang on: perang papel, teleponong luma.
        assert_eq!(
            said("Itago mo ang perang papel sa ilalim ng unan."),
            ["perang", "papel", "unan"]
        );
    }

    #[test]
    fn an_article_is_named_only_where_it_is_sure_to_be_about_the_same() {
        let words =
            "My keys. The first Apollo 11 crew saw the Apollo program and geomagnetic storms.";
        let words: Vec<&str> = words.split_whitespace().collect();
        let found = subjects(&words);
        let articles: Vec<Option<&str>> = found.iter().map(|s| s.article.as_deref()).collect();
        assert_eq!(
            articles,
            [Some("Key (lock)"), Some("Apollo 11"), None, None],
            "Apollo alone is a god: {found:?}"
        );
    }

    #[test]
    fn a_verb_is_no_thing_and_a_name_that_returns_says_what_a_word_is_about() {
        assert_eq!(
            said("I book a flight. Phone your mother."),
            ["flight", "mother"]
        );
        let talk = "Bennu has a lot of challenges for sample collection. We have huge boulders the \
            size of three-story buildings parked on the edge of that landing site. The dust of \
            Bennu gets into a vacuum cleaner.";
        let asks = asks(talk);
        let searched: Vec<&str> = asks.iter().map(|(_, ask)| ask.as_str()).collect();
        assert!(searched.contains(&"bennu"), "{searched:?}");
        assert!(searched.contains(&"bennu boulders"), "{searched:?}");
        assert!(searched.contains(&"bennu vacuum cleaner"), "{searched:?}");
        for no in ["challenges", "collection", "focused", "size", "edge"] {
            assert!(!searched.iter().any(|ask| ask.contains(no)), "{searched:?}");
        }
    }
}
