//! What the words of a video are about that a picture can show. English and Taglish, by word lists
//! and by where a word stands in its sentence: no model, and nothing leaves the computer.
//!
//! Everyday things are in [`THINGS`], with what to search for, because the word itself is often a
//! poor search ("keys" finds keyboards) and picture sites know no Tagalog. Other words count when
//! they are names, or stand where a noun stands and do not look like a verb, a time or an amount.
//! What all of it is about decides what a plain word means, and an article of the encyclopedia is
//! only believed when it speaks of the same things ([`Story`]).

use std::collections::HashSet;
use std::iter;

use crate::footage::wikipedia::Article;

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

/// What people say, what to search for, and what shows it: an article whose first picture does, a
/// "File:..." of Wikimedia Commons, or "Article|File:...|File:..." where the first picture does not.
type Thing = (&'static str, &'static str, &'static str);

/// Words people say, in English then Tagalog. The first one names it. Every picture was looked at in
/// December 2026.
#[rustfmt::skip]
const THINGS: &[(Topic, &[Thing])] = &[
    (Topic::Home, &[
        ("keys key susi", "key ring", "Key (lock)"),
        ("wallet wallets pitaka", "leather wallet", "Wallet"),
        ("bag bags backpack purse", "backpack", "Backpack"),
        ("door doors doorway pinto", "wooden door", "Door handle"),
        ("window windows bintana", "house window", "Window|File:WaterMill Window LymeRegis.jpg"),
        ("bowl bowls mangkok", "empty bowl", "Bowl"),
        ("bed beds bedroom kama kwarto", "bedroom", "Pillow"),
        ("pillow pillows unan", "pillow", "Pillow"),
        ("house houses bahay tahanan", "house", "House|File:Big single-family home 2.jpg"),
        ("kitchen kusina", "kitchen", "Kitchen"),
        ("bathroom shower banyo", "bathroom", "Bathroom|File:A good lighting in a Bathroom.jpg"),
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
        ("money cash", "cash money", "Cash"),
        ("payment pera salapi bayad gastos kita sweldo sahod", "philippine peso", "File:Philngc5pisoobv.jpg"),
        ("peso pesos piso ₱", "philippine peso", "Philippine peso|File:08 Philippine peso PHP currency - banknotes and coins of Philippine money.jpg|File:Philngc10pisoobv.jpg|File:Philngc1pisoobv.jpg"),
        ("dollar dollars $", "dollar bills", "File:Reverse of the $100 Federal Reserve Note.jpg"),
        ("coin coins barya sukli", "coins", "Coin"),
        ("savings piggy alkansya ipon mag-ipon nag-iipon makaipon makapag-ipon pag-iipon", "piggy bank", "Piggy bank"),
        ("bank banks bangko", "bank building", "Bank of the Philippine Islands"),
        ("credit utang", "credit card", "Credit card"),
        ("gold ginto", "gold bars", "Gold bar"),
        ("market palengke merkado", "street market", "Street market"),
        ("shop store stores tindahan sari-sari negosyo", "small shop", "Sari-sari store"),
        ("groceries grocery supermarket", "supermarket", "Supermarket"),
        ("receipt receipts resibo", "receipt", "File:ReceiptSwiss.jpg"),
        ("calculator calculators budget badyet", "calculator", "Calculator"),
    ]),
    (Topic::Tech, &[
        ("phone phones cellphone smartphone smartphones iphone selpon telepono", "smartphone", "Smartphone"),
        ("laptop laptops", "laptop", "MacBook Air"),
        ("computer computers pc kompyuter", "computer", "Personal computer"),
        ("keyboard keyboards", "computer keyboard", "File:QWERTY keyboard.jpg"),
        ("earphones earphone earbuds headphones headset", "earphones", "Headphones"),
        ("charger chargers cable", "phone charger", "Battery charger"),
        ("battery batteries baterya", "battery", ""),
        ("camera cameras kamera", "camera", "File:Sony Alpha ILCE-QX1 APS-C-frame camera with lens.jpeg"),
        ("microphone mic mikropono", "microphone", "Microphone"),
        ("television tv telebisyon", "television", "Television set"),
        ("robot robots", "robot", "Robot"),
        ("wifi router internet", "wifi router", "Wireless router"),
        ("server servers", "server room", "Server room"),
        ("electricity kuryente", "power lines", "Overhead power line"),
        ("bulb bulbs bumbilya", "light bulb", "Incandescent light bulb"),
        ("drone drones", "drone", ""),
        ("smartwatch", "smartwatch", "Smartwatch"),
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
        ("asteroid asteroids", "asteroid", ""),
        ("spacecraft", "spacecraft", "Spacecraft"),
        ("sleep sleeping tulog matulog natutulog", "sleeping person", "Nap"),
    ]),
    (Topic::Nature, &[
        ("ocean oceans sea waves dagat alon", "ocean waves", "Wind wave"),
        ("beach beaches", "beach", "Beach|File:Malapascua Island, Sunset on the beach, Philippines.jpg"),
        ("mountain mountains bundok", "mountain", "Mountain"),
        ("volcano volcanoes bulkan", "volcano", "Volcano"),
        ("river rivers ilog", "river", "River"),
        ("rain ulan", "rain", "Rain"),
        ("storm storms typhoon bagyo", "typhoon", "Typhoon"),
        ("flood floods flooded baha", "flood street", "Flood|File:Flood102405.JPG"),
        ("tree trees punongkahoy", "tree", "Tree"),
        ("forest forests gubat", "forest", "Forest"),
        ("plant plants halaman tanim", "potted plant", "Houseplant"),
        ("flower flowers bulaklak", "flowers", "Flower"),
        ("farm farmer farmers bukid magsasaka", "rice farmer", "Paddy field"),
        ("island islands isla", "island", "Island"),
        ("fire apoy", "fire flames", "Fire"),
        ("sunrise sunset", "sunset", "Sunset"),
        ("sun sunlight", "sun over a beach", "File:Spring Lake, New Jersey Beach at Sunrise.jpg"),
        ("cloud clouds ulap", "clouds", "Cloud|File:Cumulus clouds in fair weather.jpeg"),
        ("lightning kidlat", "lightning", "Lightning"),
        ("snow niyebe", "snow", "Snow"),
        ("drop drops droplet droplets patak", "water drops", "Drop (liquid)"),
        ("lake lakes lawa", "lake", "Lake"),
        ("waterfall waterfalls talon", "waterfall", "Waterfall"),
        ("lava magma", "lava", "Lava"),
        ("reef reefs coral corals", "coral reef", "Coral reef"),
        ("desert deserts disyerto", "desert", "Desert"),
        ("bee bees honey bubuyog", "honey bee", "Honey bee"),
        ("butterfly butterflies paru-paro", "butterfly", "Butterfly"),
        ("whale whales balyena", "whale", "Whale"),
        ("shark sharks pating", "shark", "Shark"),
        ("elephant elephants elepante", "elephant", "Elephant"),
        ("horse horses kabayo", "horse", "Horse"),
        ("cow cows cattle baka", "cow", "Cattle"),
        ("carabao kalabaw", "carabao", "Carabao"),
        ("pig pigs", "pig", "Domestic pig"),
        ("snake snakes ahas", "snake", "Snake"),
        ("eagle eagles agila", "eagle", "File:Noblest Flyer Philippine Eagle.jpg"),
        ("turtle turtles pawikan pagong", "sea turtle", "Sea turtle"),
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
        ("chicken manok", "chicken meat", "File:Chickens in market.jpg"),
        ("adobo adobong", "adobo", "Philippine adobo"),
        ("sinigang", "sinigang", "Sinigang"),
        ("lechon litson", "roast pig", "Lechon|File:Roast Suckling Pig (2505471024).jpg"),
        ("lumpia", "lumpia", "Lumpia|File:Lumpia.JPG"),
        ("pancit", "pancit", "Pancit"),
        ("sisig", "sisig", "Sisig"),
        ("tinola tinolang", "tinola", "Tinola"),
        ("bibingka", "bibingka", "Bibingka"),
        ("kare-kare", "kare-kare", "Kare-kare"),
        ("halo-halo", "halo-halo", "Halo-halo"),
        ("vinegar suka sukang", "vinegar", "File:Coconut Vinegar (8681608491).jpg"),
        ("soy toyo", "soy sauce", "Soy sauce"),
        ("garlic bawang", "garlic", "File:Opened garlic bulb with garlic clove.jpg"),
        ("onion onions sibuyas", "onion", "Onion"),
        ("ginger luya", "ginger", "File:Ginger in China 01.jpg"),
        ("tomato tomatoes kamatis", "tomato", "Tomato"),
        ("chili chilies chile sili", "chili pepper", "Chili pepper"),
        ("pepper peppercorn peppercorns paminta", "peppercorns", "File:4 color mix of peppercorns.jpg"),
        ("oil mantika", "cooking oil", "Cooking oil"),
        ("laurel", "bay leaf", "Bay leaf"),
        ("stove fire kalan apoy", "gas stove flame", "File:Gas flame.jpg"),
        ("pan wok kawali", "wok", "Wok"),
        ("knife knives kutsilyo", "kitchen knife", "Kitchen knife"),
        ("soup sabaw", "soup", "Soup"),
        ("stew nilaga nilagang", "stew", "Stew"),
        ("pizza", "pizza", "Pizza"),
        ("burger burgers hamburger", "hamburger", "Hamburger"),
        ("cheese keso", "cheese", "Cheese"),
        ("chocolate tsokolate", "chocolate", "Chocolate"),
        ("cake cakes", "cake", "Cake"),
        ("potato potatoes patatas", "potatoes", "Potato"),
        ("corn mais", "corn", "File:GEM corn.jpg"),
        ("coconut coconuts niyog buko gata", "coconut", "File:Brokencoconut.jpg"),
        ("fish isda", "fish", "Fish as food"),
        ("meat karne pork baboy beef", "meat", "Meat"),
        ("vegetable vegetables gulay", "vegetables", "Vegetable"),
        ("fruit fruits prutas", "fruit", "Fruit"),
        ("mango mangoes mangga", "mango", "Mango"),
        ("banana bananas saging", "banana", "Banana|File:Bananas.jpg"),
        ("sugar asukal", "sugar", "Sugar"),
        ("salt asin", "salt", "File:Comparison of Table Salt with Kitchen Salt.png"),
        ("breakfast almusal", "breakfast", "Breakfast"),
        ("restaurant restaurants karinderya", "restaurant", "Restaurant"),
        ("recipe luto magluto nagluluto", "cooking pan", "Cooking"),
    ]),
    (Topic::Body, &[
        ("brain brains utak", "human brain", "Human brain"),
        ("eyes mata", "eyes close up", "Human eye"),
        ("hands kamay", "hands", "Hand"),
        ("teeth ngipin toothbrush sipilyo", "toothbrush", "Toothbrush"),
        ("skin balat", "skin care", "File:Skin care cosmetics.jpg"),
        ("hair buhok", "hair", "File:Brown hair.jpg"),
        ("gym exercise ehersisyo workout", "gym exercise", "Gym"),
        ("running jogging takbo", "running shoes", "Running"),
        ("basketball", "basketball game", "Basketball"),
        ("football soccer", "football game", "Association football"),
        ("volleyball", "volleyball game", "Volleyball"),
        ("swimming langoy", "swimming pool", "Swimming (sport)"),
        ("doctor doctors doktor", "doctor", "Stethoscope"),
        ("nurse nurses nars", "nurse", "Nursing"),
        ("hospital hospitals ospital", "hospital", "Hospital"),
        ("medicine medicines pills gamot", "medicine pills", "Tablet (pharmacy)"),
        ("blood dugo", "blood test", "File:Venous and arterial blood.jpg"),
    ]),
    (Topic::People, &[
        ("family pamilya", "family", "File:Parents and their baby.jpg"),
        ("children child kids bata anak", "children playing", "Child"),
        ("baby sanggol", "baby", "Infant"),
        ("mother mom nanay", "mother and child", "File:Mother and child. Gandola Monastery. Lahaul, India. 2004.jpg"),
        ("father dad tatay", "father and child", "Father"),
        ("crowd", "crowd of people", "File:July 4 crowd at Vienna Metro station.jpg"),
        ("wedding kasal", "wedding", "Wedding"),
        ("church simbahan", "church", "Church (building)"),
        ("birthday kaarawan", "birthday cake", "Birthday cake"),
        ("concert konsiyerto", "concert", "Concert"),
    ]),
    (Topic::Work, &[
        ("book books libro aklat", "books", "Bookcase"),
        ("notebook notes kuwaderno notbuk", "notebook", "Notebook"),
        ("paper papers papel", "paper", "Paper"),
        ("pen pens bolpen ballpen", "pen", "File:GelPen.jpg"),
        ("pencil pencils lapis", "pencil", "File:Colored-Pencils.jpg"),
        ("list checklist listahan", "checklist", "Checklist"),
        ("calendar kalendaryo", "calendar", ""),
        ("school schools paaralan eskwela", "classroom", "Classroom"),
        ("teacher teachers guro titser", "teacher classroom", "Teacher"),
        ("student students estudyante", "students", "Student"),
        ("office offices opisina trabaho", "office desk", "Cubicle"),
        ("desk desks", "office desk", "File:Desk333.JPG"),
        ("meeting meetings pulong", "business meeting", "Meeting"),
        ("factory factories pabrika", "factory", "Factory"),
        ("car cars kotse sasakyan", "car", "Car"),
        ("jeepney jeepneys jeep dyip mag-jeep", "jeepney", "Jeepney"),
        ("bus buses", "bus", "Bus"),
        ("motorcycle motorcycles motorsiklo motor mag-motor", "motorcycle", "File:2009-02-14 Kawasaki Vulcan 900 Custom and Yamaha FZ6.jpg"),
        ("bicycle bike bikes bisikleta", "bicycle", "Bicycle"),
        ("traffic trapik", "traffic jam", "File:EDSA-Reliance, Ortigas view (Mandaluyong; 03-21-2021).jpg"),
        ("road roads street kalsada kalye", "street", "Street"),
        ("airplane airplanes plane planes eroplano", "airplane", "Airplane|File:American Boeing 737-800 N923NN DCA VA1.jpg"),
        ("airport paliparan", "airport", "Airport terminal"),
        ("tricycle traysikel", "motorized tricycle", "Motorized tricycle (Philippines)"),
        ("taxi taxis", "taxi", "Taxi"),
        ("ferry ferries", "ferry", "Ferry"),
        ("suitcase luggage maleta bagahe", "suitcase", "Suitcase"),
        ("hotel hotels", "hotel", "Hotel"),
        ("park parks parke", "city park", "Park"),
        ("mall malls", "shopping mall", "Shopping mall"),
        ("apartment apartments condo condominium rent renta upa", "apartment building", "Apartment"),
        ("train trains tren", "train", "Train"),
        ("ship ships boat boats barko bangka", "ship", "Ship"),
        ("city cities lungsod siyudad", "city skyline", "Skyline"),
        ("bridge bridges tulay", "bridge", "Bridge"),
        ("building buildings gusali", "building", "High-rise building"),
    ]),
    // What is on the table in a recipe is elsewhere in a story about a place or an animal.
    (Topic::Nature, &[
        ("rice palay palayan", "rice field", "File:Banaue Rice Terrace Close Up (2).JPG"),
        ("water tubig", "body of water", "Body of water"),
        ("fish fishes isda", "fish in water", "Fish"),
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

/// What people do, and words that say how or how much. They stand where a noun could. And friends:
/// whoever is in a picture is a stranger.
const DOINGS: &str = "save try put spend charge waste start stop open close push pull read write \
    watch listen click tap share follow subscribe comment like post check add remove change fix \
    build buy sell sold pay paid cost costs send sent leave left live lives lose lost learn learned \
    teach use play played run runs walk walked stand sit eat drink cook wash clean grow grew break \
    broke fall fell rise raise raises cut hold hit hits throw catch pick choose plan plans hope \
    wish love hate enjoy travel ride drive drove fly wait stay reach reached become set sets gave \
    lead leads led meet met join pass meant hear heard speak spoke ask answer notice remember \
    forget believe understand explain include includes happen create creates design improve \
    increase reduce avoid protect support serve control cause causes affect repeat focus focused \
    friend friends barkada kaibigan kaibigang study respond responds arrive arrived descent depends matter matters last lasts step steps \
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

/// Things that are also something people do: "farmers still plant rice", "we ship it".
const ALSO_VERBS: &str = "plant plants ship ships book books phone phones water waters shop shops \
    store stores cook cooks rock rocks run train trains fish fire fires milk map maps list lists \
    table house bank banks bag bags park parks coin count camera gift light lamp bike board dress \
    match fan farm farms film salt bus paper pen clock cloud clouds rain rains storm storms snow \
    flood floods pencil cable";

/// Words between somebody and what they do.
const ADVERBS: &str = "still often usually always never also really even only sometimes rarely \
    together already soon once actually now just";

/// Words that a sentence begins with before a name: "Visit Cebu".
const HELLOS: &str = "visit see hello hi hey dear thanks thank moving living going making growing \
    cooking inside outside maybe perhaps according legend legends rumor welcome discover explore \
    remembering introducing today why how what when where who which did does kung bakit paano ano \
    sino saan kailan kumusta";

/// Words of space, flight and the weather, of which NASA has pictures.
const SKY: &str = "space spaceflight nasa rocket moon planet star galaxy telescope asteroid \
    comet meteor astronaut orbit satellite spacecraft mars venus jupiter saturn neptune uranus \
    mercury pluto solar lunar eclipse aurora nebula universe cosmos apollo hubble launch lander \
    aircraft airline pilot jet aviation helicopter runway hurricane typhoon storm climate weather \
    tornado thunderstorm rain cloud bagyo ulan";

/// Words of the past, of which the Internet Archive has films.
const PAST: &str = "war battle soldier army empire king queen revolution colonial colony ancient \
    century medieval kasaysayan digmaan bayani";

/// Things that are everywhere: a picture of the rain says nothing of how clouds are made.
const EVERYWHERE: &str = "rain sun cloud water drop snow lightning fire ocean storm flood sleep \
    stars";

/// What people ask of who watches.
const CALLS: &str = "comment comments follow subscribe share save i-save i-share i-follow i-like \
    i-try i-comment tag tell link bio";

/// Things that look different in every country. The encyclopedia shows a street in London.
const LOCAL: &str = "road bus house car school church mountain forest river lake island building \
    city bridge train market farm office hotel park mall apartment taxi ferry child mother father \
    family wedding kitchen student teacher";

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

/// The everyday thing a word names, first the one that suits what all of it is about: "apoy" in a
/// recipe is the stove. "perang" is "pera" with the little word "na" on it.
fn thing(word: &str, about: Option<Topic>) -> Option<(Topic, &'static Thing)> {
    let find = |word: &str| {
        let rows = THINGS
            .iter()
            .flat_map(|(topic, rows)| rows.iter().map(|row| (*topic, row)));
        let mut rows = rows.filter(|(_, row)| listed(row.0, word));
        let first = rows.next()?;
        let suits = |row: &(Topic, &Thing)| Some(row.0) == about;
        Some(if suits(&first) {
            first
        } else {
            rows.find(suits).unwrap_or(first)
        })
    };
    let linked = word
        .strip_suffix("ng")
        .filter(|stem| stem.len() > 3 && stem.ends_with(['a', 'e', 'i', 'o', 'u']));
    let sign = word.chars().next().filter(|c| "₱$".contains(*c));
    find(word)
        .or_else(|| find(singular(word)))
        .or_else(|| find(linked?))
        .or_else(|| sign.and_then(|sign| find(sign.encode_utf8(&mut [0; 4]))))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A person, a place or a work.
    Name,
    /// An everyday thing of [`THINGS`].
    Thing(Topic),
    /// Any other word. It says something only together with what all of it is about: the slopes of
    /// Mayon, the boulders of Bennu.
    Plain,
}

/// Something a picture can show, where it is said.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Subject {
    /// Which of the words names it.
    pub word: usize,
    /// How sure it is that a picture of it can be found; higher comes first.
    pub score: u8,
    pub kind: Kind,
    /// Words that say what it is. A picture of it has one of them in its title.
    pub names: Vec<String>,
    /// Titles that the English Wikipedia may have an article about it under, best first.
    pub articles: Vec<String>,
    /// The articles, or the "File:..." of Wikimedia Commons, whose picture shows it, best first.
    pub pictures: Vec<String>,
    /// What to search for, best first.
    pub tries: Vec<String>,
    /// What all of it is about, when any picture of that suits all of it ([`Story::wide`]).
    pub main: bool,
}

impl Subject {
    /// What it is called, in English.
    pub fn name(&self) -> &str {
        self.tries.last().map_or("", String::as_str)
    }

    fn thing(word: usize, topic: Topic, row: &Thing) -> Self {
        let (all, ask, article) = *row;
        let own = all.split(' ').next().unwrap_or(ask);
        let names = all.split(' ').chain(ask.split(' ').next_back());
        let mut shown: Vec<String> = article.split('|').map(str::to_owned).collect();
        let article = shown[0].clone();
        if shown.len() > 1 {
            shown.remove(0);
        }
        shown.retain(|title| !title.is_empty());
        Self {
            word,
            score: 10,
            kind: Kind::Thing(topic),
            names: (names.filter(|name| name.chars().count() > 1))
                .map(str::to_owned)
                .collect(),
            articles: Some(article)
                .filter(|title| !title.is_empty() && !title.starts_with("File:"))
                .into_iter()
                .collect(),
            pictures: shown,
            tries: (iter::once(ask).chain(Some(own).filter(|own| *own != ask)))
                .map(str::to_owned)
                .collect(),
            main: false,
        }
    }

    fn named(word: usize, titles: Vec<String>, names: Vec<String>) -> Self {
        Self {
            word,
            score: NAME,
            kind: Kind::Name,
            names,
            tries: vec![titles[0].to_lowercase()],
            articles: titles,
            pictures: Vec::new(),
            main: false,
        }
    }

    /// Whether two of them are about the same.
    fn is(&self, other: &Subject) -> bool {
        match (self.kind, other.kind) {
            (Kind::Thing(_), Kind::Thing(_)) => self.names[0] == other.names[0],
            _ => self.names.iter().any(|name| other.names.contains(name)),
        }
    }
}

/// Something other than an everyday thing is this good at the most and at the least.
const NAME: u8 = 8;
const NOUN: u8 = 5;

/// The words of a video, read as one text: what it is about, and what it names that a picture can
/// show, in the order it is said.
#[derive(Clone, Debug)]
pub(crate) struct Story {
    words: Vec<String>,
    said: Vec<String>,
    topic: Option<Topic>,
    tagalog: bool,
    /// Everything that is named, before anybody knows what all of it is about.
    named: Vec<Subject>,
    /// Words of the first sentences that may be the name of what it is about, to be looked up.
    maybe: Vec<Subject>,
    /// What is named, and those of the others, with the articles that are sure to be about them.
    known: Vec<Subject>,
    sure: Vec<Subject>,
    pub subjects: Vec<Subject>,
    /// What all of it is about, when there is one such thing.
    pub about: Option<Subject>,
    /// Whether that is in space, in the air or in the past, so that NASA and the Internet Archive
    /// have pictures of it. One word is not enough: a volcano has a cone, and so has a rocket.
    pub archives: bool,
}

impl Story {
    pub fn of(words: &[&str]) -> Self {
        let said: Vec<String> = words.iter().map(|word| bare(word)).collect();
        let mut story = Self {
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            tagalog: said.iter().filter(|word| listed(TAGALOG, word)).count() * 12 > said.len(),
            said,
            topic: topic(words),
            named: Vec::new(),
            maybe: Vec::new(),
            known: Vec::new(),
            sure: Vec::new(),
            subjects: Vec::new(),
            about: None,
            archives: false,
        };
        story.read(words);
        story.settle(&[]);
        story
    }

    fn read(&mut self, words: &[&str]) {
        let said = &self.said;
        let names = names(words, said);
        let is_name = |at: usize| names.iter().any(|(name, _)| *name == at);
        let first_sentences = {
            let mut ends = (0..words.len()).filter(|&i| ends_sentence(words[i]));
            ends.next();
            ends.next().unwrap_or(words.len())
        };
        let mut i = 0;
        while i < words.len() {
            let next = i + 1;
            let starts = i == 0 || ends_sentence(words[i - 1]);
            let known = thing(&said[i], self.topic).filter(|_| !acts(words, said, i));
            let span = is_name(i).then(|| span(words, said, i));
            // "Mayon Volcano" is no volcano like any other, and "GOLD" is a mission.
            let known = known.filter(|_| {
                span.as_ref()
                    .is_none_or(|span| span.len() == 1 && !capitals(words[i]))
            });
            if let Some((topic, row)) = known {
                // Which one it is: a geomagnetic storm looks like no other storm.
                let which = i.checked_sub(1).filter(|&before| {
                    !stops(words[before])
                        && thing(&said[before], None).is_none()
                        && (!self.tagalog || foreign(&said[before]))
                        && says_which(&said[before])
                });
                self.named.push(match which {
                    Some(which) => plain(i, &said[which..=i]),
                    None => Subject::thing(i, topic, row),
                });
            } else if let Some(span) = span {
                let title = |at: std::ops::Range<usize>| {
                    let name = words[at].iter();
                    let name = name.map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()));
                    name.collect::<Vec<_>>().join(" ")
                };
                // "Visit Cebu" begins with a word that may not belong to the name.
                let rest = || {
                    span.clone()
                        .skip(1)
                        .any(|at| thing(&said[at], None).is_none())
                };
                let unsure = span.len() > 1
                    && (span.start == 0 || ends_sentence(words[span.start - 1]))
                    && rest();
                let mut titles = vec![title(span.clone())];
                titles.extend(unsure.then(|| title(span.start + 1..span.end)));
                let own = |at: &usize| {
                    said[*at].chars().count() > 2
                        && thing(&said[*at], None).is_none()
                        && !listed(DOINGS, &said[*at])
                };
                let mut own: Vec<String> = (span.clone().filter(own))
                    .map(|at| said[at].clone())
                    .collect();
                if own.is_empty() {
                    own = said[span.clone()].to_vec();
                    own.retain(|word| word.chars().count() > 2 || span.len() == 1);
                }
                self.named.push(Subject::named(i, titles, own));
                i = span.end - 1;
            } else if (!self.tagalog || foreign(&said[i])) && noun(words, said, i) {
                // "landing site", "plasma bubbles": the last word is what it is.
                let pair = !stops(words[i])
                    && next < words.len()
                    && thing(&said[next], None).is_none()
                    && !is_name(next)
                    && looks_like_noun(&said[next]);
                let last = if pair { next } else { i };
                // "landing site", "geomagnetic field"
                let first = match i.checked_sub(1) {
                    Some(before) if !stops(words[before]) && says_which(&said[before]) => before,
                    _ => i,
                };
                self.named.push(plain(i, &said[first..=last]));
                i = last;
            } else if i < first_sentences
                && (stops(words[i]) || !is_name(next))
                && looks_like_noun(&said[i])
                && (starts && words[i].starts_with(char::is_uppercase)
                    || self.tagalog && !starts && listed("ang ng sa yung si ni", &said[i - 1]))
            {
                // "Mayon erupted in 2018", "bakit maasim ang sinigang"
                let title = vec![words[i].trim_matches(|c: char| !c.is_alphanumeric()).into()];
                let own = vec![said[i].clone()];
                self.maybe.push(Subject::named(i, title, own));
            }
            i += 1;
        }
        if self.at_home() {
            let things = self.named.iter_mut();
            let local = things.filter(|s| {
                matches!(s.kind, Kind::Thing(_))
                    && listed(LOCAL, &s.names[0])
                    && !s.pictures.iter().any(|title| title.contains("Philippine"))
            });
            for thing in local {
                thing.pictures.clear();
                thing.tries = vec![format!("philippine {}", thing.tries[0])];
            }
        }
        let nouns = self.named.iter().filter(|s| s.kind == Kind::Plain);
        let nouns = nouns.filter(|noun| noun.word < first_sentences);
        let nouns = nouns.map(|noun| {
            let title = noun.tries[0].clone();
            Subject::named(noun.word, vec![title], noun.names.clone())
        });
        self.maybe.extend(nouns.collect::<Vec<_>>());
    }

    /// Whether it plays in the Philippines: a video in Tagalog does without saying so.
    fn at_home(&self) -> bool {
        const HOME: [&str; 5] = ["philippin", "filipin", "pilipin", "pinoy", "manila"];
        let named = |word: &String| HOME.iter().any(|home| word.starts_with(home));
        self.tagalog || self.said.iter().any(named)
    }

    /// What to look up to know which names are what: people, places, and what may be one. Those
    /// that are said most come first.
    pub fn titles(&self) -> Vec<String> {
        let names = self.named.iter().filter(|s| s.kind == Kind::Name);
        let mut names: Vec<&Subject> = names.collect();
        names.sort_by_key(|name| std::cmp::Reverse(self.times(name)));
        let mut titles: Vec<String> = Vec::new();
        for title in names
            .into_iter()
            .chain(&self.maybe)
            .flat_map(|s| &s.articles)
        {
            if !titles.contains(title) {
                titles.push(title.clone());
            }
        }
        titles
    }

    /// Takes in what the encyclopedia says of [`Story::titles`], and settles what all of it is about.
    /// An article counts only when it speaks of what the video speaks of: Bennu is also a god.
    pub fn settle(&mut self, articles: &[Article]) {
        let context = self.context();
        // Many words agree with something by chance.
        let need = 2 + context.len() / 25;
        let checked = |subject: &Subject, need: usize| {
            subject.articles.iter().find_map(|title| {
                let article = articles.iter().find(|article| article.asked == *title)?;
                (self.agrees(&context, article) >= need).then(|| article.clone())
            })
        };
        let mut named = self.named.clone();
        for subject in named.iter_mut().filter(|s| s.kind == Kind::Name) {
            // Two words are seldom the name of something else.
            let many = subject.articles[0].contains(' ');
            match checked(subject, if many { need - 1 } else { need }) {
                Some(article) => subject.know(&article),
                None => subject.articles.clear(),
            }
        }
        let mut sure = self.maybe.clone();
        sure.retain_mut(|maybe| {
            // More things have a name with a small letter than a video is about.
            let capital = self.words[maybe.word].starts_with(char::is_uppercase);
            let article = checked(maybe, need + usize::from(!capital && !self.tagalog));
            article.inspect(|article| maybe.know(article)).is_some()
        });
        self.sure = sure;
        self.known = named;
        // The name it begins with comes before all others, once it is known what that is.
        let others = if self.opens().is_some() {
            Vec::new()
        } else {
            self.sure.clone()
        };
        self.finish(&others, articles);
    }

    /// The word it begins with, when that may be a name and no article was sure to be about it. In
    /// Tagalog a verb comes first.
    fn opens(&self) -> Option<&Subject> {
        let first = self.maybe.iter().find(|maybe| maybe.word == 0)?;
        let known = self.sure.iter().any(|sure| sure.word == 0);
        let capital = self.words[0].starts_with(char::is_uppercase);
        (capital && !known && !self.tagalog).then_some(first)
    }

    /// Settles what all of it is about, and what its plain words are with that.
    fn finish(&mut self, maybe: &[Subject], articles: &[Article]) {
        self.subjects = self.known.clone();
        self.about = self.most(maybe);
        let Some(about) = self.about.clone() else {
            // "The slopes" of nothing in particular are the slopes of anything.
            self.subjects.retain(|subject| subject.kind != Kind::Plain);
            self.archives = self.speaks_of(&[SKY, PAST], &[]);
            return;
        };
        if maybe.iter().any(|maybe| maybe.names == about.names) {
            let same = |word: &String| {
                about
                    .names
                    .iter()
                    .any(|name| singular(name) == singular(word))
            };
            for at in (0..self.said.len()).filter(|at| same(&self.said[*at])) {
                self.subjects.retain(|known| known.word != at);
                self.subjects.push(Subject {
                    word: at,
                    ..about.clone()
                });
            }
            self.subjects.sort_by_key(|subject| subject.word);
        }
        self.archives = self.speaks_of(&[SKY, PAST], articles);
        let one = about.kind == Kind::Name;
        let called: Vec<&str> = about.name().split(' ').collect();
        let wide = self.wide();
        let said = &self.said;
        // Boulders "the size of a house" are no house.
        self.subjects.retain(|subject| {
            let before = &said[subject.word.saturating_sub(4)..subject.word];
            subject.kind == Kind::Name
                || !before.iter().any(|w| listed("size bigger larger than", w))
        });
        for subject in &mut self.subjects {
            // "Next to a volcano" in a story about Mayon Volcano is next to that one.
            let that = one
                && subject
                    .names
                    .iter()
                    .any(|name| called.contains(&name.as_str()));
            if that && subject.kind != Kind::Name {
                *subject = Subject {
                    word: subject.word,
                    ..about.clone()
                };
            }
            subject.main = wide && subject.is(&about);
            // "The church" and "his mother" in such a story are not any church and any mother.
            let own = match subject.kind {
                Kind::Thing(Topic::People) => true,
                Kind::Thing(_) => {
                    subject.word > 0 && listed("the its his her their our", &said[subject.word - 1])
                }
                _ => false,
            };
            if one && own && !subject.main {
                *subject = Subject {
                    names: subject.names.clone(),
                    ..plain(subject.word, &[subject.names[0].clone()])
                };
            }
            if subject.kind == Kind::Plain && !subject.tries[0].contains(about.name()) {
                subject.tries[0] = format!("{} {}", about.name(), subject.tries[0]);
            }
        }
        // The dust of the rain is any dust.
        self.subjects
            .retain(|subject| wide || subject.kind != Kind::Plain);
    }

    /// Whom or what it is about when no article was sure to be about that.
    fn doubt(&self) -> Option<Subject> {
        let unknown = |about: &&Subject| about.kind == Kind::Name && about.articles.is_empty();
        self.opens()
            .or(self.about.as_ref().filter(unknown))
            .cloned()
    }

    /// A search for the article about what all of it is about, when its own name does not lead there:
    /// "bennu asteroid".
    pub fn unclear(&self) -> Option<String> {
        let doubt = self.doubt()?;
        let things = self.subjects.iter();
        let things = things.filter(|s| matches!(s.kind, Kind::Thing(_)));
        // The one that says most: space before a house.
        let near = things.max_by_key(|s| {
            let sky = s.kind == Kind::Thing(Topic::Sky);
            (sky, self.times(s), std::cmp::Reverse(s.word))
        });
        let near = near.map_or("", |s| s.names[0].as_str());
        Some(format!("{} {near}", doubt.name()).trim().to_owned())
    }

    /// Takes the one of the articles a search found that is about it.
    pub fn found(&mut self, articles: &[Article]) {
        let Some(mut doubt) = self.doubt() else {
            return;
        };
        let context = self.context();
        let own = |article: &&Article| {
            let title = article.title.to_lowercase();
            doubt.names.iter().any(|name| title.contains(name.as_str()))
                && self.agrees(&context, article) >= 2 + context.len() / 25
        };
        let Some(article) = articles.iter().find(own).cloned() else {
            let sure = self.sure.clone();
            return self.finish(&sure, &[]);
        };
        doubt.pictures = article.picture.iter().cloned().collect();
        doubt.articles = vec![article.title.clone()];
        for subject in self.known.iter_mut().filter(|s| s.kind == Kind::Name) {
            if subject.is(&doubt) {
                (subject.pictures, subject.articles) =
                    (doubt.pictures.clone(), doubt.articles.clone());
            }
        }
        self.finish(std::slice::from_ref(&doubt), &[article]);
    }

    /// What the words from `from` to `to` speak of, in English.
    pub fn near(&self, from: usize, to: usize) -> Vec<String> {
        let mut near: Vec<String> = Vec::new();
        for word in &self.said[from.min(to)..to.min(self.said.len())] {
            let year = word
                .parse()
                .is_ok_and(|year: u32| (1000..2100).contains(&year));
            if let Some((_, row)) = thing(word, self.topic) {
                near.extend(row.0.split(' ').next().map(str::to_owned));
            } else if year || tells(word) && (!self.tagalog || foreign(word)) {
                near.push(word.clone());
            }
        }
        near.sort();
        near.dedup();
        near
    }

    fn context(&self) -> Vec<String> {
        self.near(0, self.said.len())
    }

    /// How many things that the video speaks of an article speaks of, too.
    fn agrees(&self, context: &[String], article: &Article) -> usize {
        let split = |text: &str| -> Vec<String> {
            let words = text.split(|c: char| !c.is_alphanumeric());
            words.map(str::to_lowercase).collect()
        };
        let (title, text) = (split(&article.asked), split(&article.text));
        let own = |word: &&String| !title.iter().any(|title| akin(title, word));
        let context = context.iter().filter(own);
        let same = context.filter(|word| text.iter().any(|other| akin(other, word)));
        // A video in Tagalog names things of the Philippines without saying so.
        let home = self.tagalog
            && text
                .iter()
                .any(|w| w.starts_with("philippin") || w.starts_with("filipin"));
        same.count() + usize::from(home)
    }

    /// How often it is named.
    fn times(&self, subject: &Subject) -> usize {
        let named = |word: &&String| match subject.kind {
            Kind::Thing(_) => {
                let row = thing(word, self.topic).map(|(_, row)| row.0);
                row.and_then(|all| all.split(' ').next()) == Some(subject.names[0].as_str())
            }
            _ => (subject.names.iter()).any(|name| singular(name) == singular(word)),
        };
        self.said.iter().filter(named).count().max(1)
    }

    /// What is named most, and early: a video says soon what it is about.
    fn most(&self, maybe: &[Subject]) -> Option<Subject> {
        let first = self.words.iter().position(|word| ends_sentence(word));
        let first = first.unwrap_or(self.words.len());
        let weight = |subject: &Subject| {
            let early = if subject.word <= first { 3 } else { 0 };
            let sure = usize::from(!subject.articles.is_empty() && subject.kind == Kind::Name);
            2 * self.times(subject) + early + 2 * sure
        };
        let named = self.subjects.iter().filter(|s| s.kind != Kind::Plain);
        let named = named.chain(maybe);
        let best = named.max_by_key(|s| (weight(s), std::cmp::Reverse(s.word)))?;
        (weight(best) >= 5).then(|| Subject {
            main: true,
            ..best.clone()
        })
    }

    /// Whether any picture of what it is about suits any of its sentences. One of a phone does not.
    pub fn wide(&self) -> bool {
        self.about.as_ref().is_some_and(|about| match about.kind {
            Kind::Name => true,
            Kind::Thing(topic) => {
                matches!(topic, Topic::Food | Topic::Nature | Topic::Sky)
                    && !listed(EVERYWHERE, &about.names[0])
            }
            Kind::Plain => false,
        })
    }

    /// Whether every third sentence, or the article about what all of it is about, speaks of one of
    /// these.
    fn speaks_of(&self, lists: &[&str], articles: &[Article]) -> bool {
        let speaks = |word: &str| {
            let one = singular(word);
            let any = lists
                .iter()
                .any(|list| listed(list, word) || listed(list, one));
            any.then(|| one.to_owned())
        };
        let about = self.about.as_ref().and_then(|about| {
            articles
                .iter()
                .find(|article| about.articles.first() == Some(&article.title))
        });
        if let Some(article) = about {
            let words = article.text.split(|c: char| !c.is_alphanumeric());
            let words = words.map(str::to_lowercase);
            let sky: HashSet<String> = words.filter(|w| listed(SKY, singular(w))).collect();
            return sky.len() >= 3;
        }
        let mut sentences = 1;
        let (mut speak, mut known) = (HashSet::new(), HashSet::new());
        for (word, said) in self.words.iter().zip(&self.said) {
            if let Some(one) = speaks(said) {
                speak.insert(sentences);
                known.insert(one);
            }
            sentences += usize::from(ends_sentence(word));
        }
        known.len() >= 2 && speak.len() * 3 >= sentences
    }

    /// Whether the words from `from` to `to` ask the viewer for something.
    pub fn calls(&self, from: usize, to: usize) -> bool {
        self.said[from..to].iter().any(|word| listed(CALLS, word))
    }
}

impl Subject {
    fn know(&mut self, article: &Article) {
        self.pictures = article.picture.iter().cloned().collect();
        self.articles = vec![article.title.clone()];
        self.tries = vec![article.asked.to_lowercase()];
        // Without the word before it that was no part of the name.
        let asked = self.tries[0].clone();
        self.names.retain(|name| asked.contains(name.as_str()));
        if self.names.is_empty() {
            self.names = vec![asked];
        }
    }
}

/// Something that is in no list. What it belongs to comes in front of it later.
fn plain(word: usize, said: &[String]) -> Subject {
    Subject {
        word,
        score: NOUN + u8::from(said.len() > 1),
        kind: Kind::Plain,
        names: said.last().cloned().into_iter().collect(),
        articles: Vec::new(),
        pictures: Vec::new(),
        tries: vec![said.join(" ")],
        main: false,
    }
}

/// The words of the name that word `i` is a part of: "Kennedy Space Center", "Apollo 11".
fn span(words: &[&str], said: &[String], i: usize) -> std::ops::Range<usize> {
    let capital = |at: usize| words[at].starts_with(char::is_uppercase);
    let number = |at: usize| said[at].parse::<u8>().is_ok();
    let (mut first, mut last) = (i, i);
    while last + 1 < words.len() && !stops(words[last]) && (capital(last + 1) || number(last + 1)) {
        last += 1;
    }
    while first > 0 && !stops(words[first - 1]) && capital(first - 1) {
        let starts = first == 1 || ends_sentence(words[first - 2]);
        if starts && !may_be_name(&said[first - 1]) {
            break;
        }
        first -= 1;
    }
    first..last + 1
}

/// Whether a word that has a capital only because a sentence begins could be a name.
fn may_be_name(word: &str) -> bool {
    word.chars().count() >= 3
        && !word.contains('\'')
        && ![
            TIMES,
            DOINGS,
            PLAIN,
            BEFORE_NOUN,
            BEFORE_VERB,
            TAGALOG,
            HELLOS,
        ]
        .iter()
        .any(|list| listed(list, word))
        && !super::documentary::filler(word)
}

/// Whether a word says what a text is about.
fn tells(word: &str) -> bool {
    word.chars().count() >= 4
        && word.chars().all(char::is_alphabetic)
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

/// Whether a word is something to eat or drink.
pub(super) fn is_food(word: &str) -> bool {
    thing(word, Some(Topic::Food)).is_some_and(|(topic, _)| topic == Topic::Food)
}

/// Whether two words have one root: "erupted" and "eruption", "volcano" and "volcanic".
pub(super) fn akin(a: &str, b: &str) -> bool {
    const ENDS: &str =
        "s es ed ing ion ions er ers or al ally ic y ies ly ity ment ist o os oes e a an";
    let same: usize = (a.chars().zip(b.chars()))
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let end = |end: &str| end.is_empty() || listed(ENDS, end);
    a == b || same >= 4 && end(&a[same..]) && end(&b[same..])
}

/// What the whole of it is about, by the things that are named.
pub(crate) fn topic(words: &[&str]) -> Option<Topic> {
    let mut times: Vec<(Topic, usize)> = Vec::new();
    for (topic, _) in words.iter().filter_map(|word| thing(&bare(word), None)) {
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
    let capital = |i: usize| words[i].starts_with(char::is_uppercase);
    let beside = |i: usize| {
        let before = i
            .checked_sub(1)
            .filter(|&before| !stops(words[before]) && capital(before));
        before.is_some_and(|before| may_be_name(&said[before]) || before > 0 && capital(before - 1))
    };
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
            // "Space" is no name, and "Kennedy Space Center" is one.
            && (!listed(DOINGS, name) || beside(i))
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

/// Whether a word is what somebody does: "I book a flight", "Phone your mother", "farmers still
/// plant rice".
fn acts(words: &[&str], said: &[String], i: usize) -> bool {
    let before = i.checked_sub(1).filter(|&before| !stops(words[before]));
    let before = before.map(|before| said[before].as_str());
    let after = said.get(i + 1).filter(|_| !stops(words[i]));
    if before.is_some_and(|word| listed(BEFORE_NOUN, word)) && before != Some("to") {
        return false;
    }
    let taken = |word: &String| listed(AFTER_VERB, word);
    if let Some(after) = after.filter(|_| listed(ALSO_VERBS, &said[i])) {
        let something = taken(after) || thing(after, None).is_some();
        let Some(before) = before else {
            return something;
        };
        let somebody = before.len() > 3 && before.ends_with('s') && !before.ends_with("ss");
        return (something || after.ends_with('s') && looks_like_noun(after))
            && (somebody || listed(BEFORE_VERB, before) || listed(ADVERBS, before));
    }
    before.is_none_or(|word| listed(BEFORE_VERB, word)) && after.is_some_and(taken)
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

    fn story(text: &str) -> Story {
        let words: Vec<&str> = text.split_whitespace().collect();
        Story::of(&words)
    }

    /// The word and the first thing to search for.
    fn asks(story: &Story) -> Vec<(&str, &str)> {
        let found = story.subjects.iter();
        found
            .map(|s| (story.said[s.word].as_str(), s.tries[0].as_str()))
            .collect()
    }

    fn said(text: &str) -> Vec<String> {
        let story = story(text);
        asks(&story)
            .into_iter()
            .map(|(word, _)| word.to_owned())
            .collect()
    }

    fn article(asked: &str, text: &str) -> Article {
        Article {
            asked: asked.into(),
            title: format!("{asked} (article)"),
            text: text.into(),
            picture: Some(format!("File:{asked}.jpg")),
        }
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
        let story = story(EN);
        assert_eq!(story.topic, Some(Topic::Home));
        assert_eq!(story.about, None, "about many things");
        assert!(!story.archives);
    }

    #[test]
    fn taglish_is_searched_in_english_and_its_verbs_are_left_out() {
        let saving = story(TL);
        let of = |word: &str| {
            let asks = asks(&saving);
            asks.iter()
                .find(|(said, _)| *said == word)
                .map(|a| a.1.to_owned())
        };
        assert_eq!(of("₱50").as_deref(), Some("philippine peso"));
        assert_eq!(of("mag-ipon").as_deref(), Some("piggy bank"));
        assert_eq!(of("bayad").as_deref(), Some("philippine peso"));
        assert_eq!(of("bank").as_deref(), Some("bank building"));
        assert_eq!(saving.subjects.len(), 6);
        assert_eq!(saving.topic, Some(Topic::Money));
        // The little words hang on: perang papel, teleponong luma.
        assert_eq!(
            said("Itago mo ang perang papel sa ilalim ng unan."),
            ["perang", "papel", "unan"]
        );
    }

    #[test]
    fn a_recipe_is_about_its_dish_and_its_fire_is_the_stove() {
        let adobo = story(
            "Bakit matabang ang adobo mo? Hinahalo mo agad ang suka. Kulang sa bawang. Pakuluan mo \
             sa mahinang apoy. Kalahating kilo ng manok, ₱120 lang.",
        );
        assert_eq!(adobo.about.as_ref().unwrap().names[0], "adobo");
        assert!(adobo.wide() && adobo.subjects[0].main);
        assert!(asks(&adobo).contains(&("suka", "vinegar")));
        assert!(asks(&adobo).contains(&("bawang", "garlic")));
        assert!(asks(&adobo).contains(&("apoy", "gas stove flame")));
        let camp = story("The forest was dark. We lit a fire by the river.");
        assert!(asks(&camp).contains(&("fire", "fire flames")));
    }

    #[test]
    fn a_name_that_begins_a_sentence_is_a_name() {
        let mayon = story(
            "Mayon Volcano looks perfect. The cone is 2,462 meters high. Farmers still plant rice on \
             the slopes. Would you live next to a volcano?",
        );
        let about = mayon.about.as_ref().unwrap();
        assert_eq!(
            (about.name(), about.names.as_slice()),
            ("mayon volcano", &["mayon".to_owned()][..])
        );
        let asks = asks(&mayon);
        assert!(asks.contains(&("cone", "mayon volcano cone")), "{asks:?}");
        assert!(
            asks.contains(&("slopes", "mayon volcano slopes")),
            "{asks:?}"
        );
        assert!(!asks.iter().any(|(said, _)| *said == "plant"), "{asks:?}");
        assert!(!mayon.archives, "a cone is no spaceship");
        assert_eq!(
            said("Visit Cebu before you buy a house."),
            ["cebu", "house"]
        );
    }

    #[test]
    fn a_plain_word_of_nothing_in_particular_is_not_searched_for() {
        assert_eq!(said("I book a flight. Phone your mother."), ["mother"]);
        assert!(said("My friend is always late. Share it with a friend.").is_empty());
    }

    #[test]
    fn a_street_in_a_story_from_the_philippines_is_not_one_in_london() {
        let road = |text: &str| {
            let words: Vec<&str> = text.split(' ').collect();
            let found = Story::of(&words).subjects.into_iter();
            let mut found = found.filter(|subject| subject.names[0] == "road");
            let road = found.next().expect("a road");
            (road.pictures, road.tries)
        };
        let (pictures, tries) = road("The jeepney is the king of the road in the Philippines.");
        assert!(pictures.is_empty());
        assert_eq!(tries, ["philippine street"]);
        let (pictures, _) = road("Ang jeep ang hari ng kalsada at lahat ay sumasakay dito.");
        assert!(pictures.is_empty());
        let (pictures, _) = road("The road to the airport is closed.");
        assert_eq!(pictures, ["Street"]);
        assert_eq!(
            said("We had to correct the course. Here is the path."),
            [""; 0]
        );
        assert_eq!(
            said("We ship it. They plant rice. Some plants need water."),
            ["rice", "plants", "water"]
        );
    }

    #[test]
    fn an_article_counts_only_when_it_speaks_of_the_same() {
        let mut talk = story(
            "Bennu is an asteroid. We have huge boulders parked on the edge of that landing site. The \
             spacecraft took a sample of Bennu back to Earth. NASA is happy.",
        );
        assert!(talk.archives);
        assert!(
            asks(&talk)
                .iter()
                .any(|(_, ask)| *ask == "bennu landing site")
        );
        assert!(talk.titles().contains(&"Bennu".to_owned()));
        let god = article(
            "Bennu",
            "Ancient Egyptian deity linked with the Sun and rebirth.",
        );
        talk.settle(std::slice::from_ref(&god));
        assert!(talk.about.as_ref().unwrap().pictures.is_empty());
        assert_eq!(talk.unclear().as_deref(), Some("bennu asteroid"));
        let rock = Article {
            title: "101955 Bennu".into(),
            ..article(
                "",
                "A near-Earth asteroid with boulders. A spacecraft took a sample.",
            )
        };
        talk.found(&[god, rock]);
        assert_eq!(talk.about.as_ref().unwrap().articles, ["101955 Bennu"]);
        assert!(
            talk.subjects
                .iter()
                .filter(|s| s.main)
                .all(|s| !s.pictures.is_empty())
        );
    }

    #[test]
    fn what_no_list_knows_is_looked_up() {
        let mut soup =
            story("Bakit maasim ang batchoy mo? Kulang sa sabaw at sibuyas ang batchoy.");
        assert_eq!(soup.about, None);
        assert!(
            soup.titles().contains(&"batchoy".to_owned()),
            "{:?}",
            soup.titles()
        );
        soup.settle(&[
            article("batchoy", "Filipino noodle soup with pork and onion."),
            article("maasim", "A town in Sarangani."),
        ]);
        assert_eq!(soup.about.as_ref().unwrap().name(), "batchoy");
        assert_eq!(soup.subjects.iter().filter(|s| s.main).count(), 2);
    }
}
