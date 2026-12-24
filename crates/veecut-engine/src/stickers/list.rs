//! The pictures among the stickers: Microsoft's Fluent Emoji in their 3D style (MIT, see
//! `assets/stickers/LICENSE.txt`), 256 pixels wide, under their original file names.
//! `scripts/stickers.py` fetches and converts what this list names, so a new one is a line here.

use super::{Art, Group, Sticker};

/// A row: the file, the name on the card, and more words people look for, English then Tagalog.
macro_rules! pictures {
    ($($group:ident { $($file:literal $name:literal $words:literal)* })*) => {
        &[$($(Sticker {
            file: $file,
            name: $name,
            group: Group::$group,
            words: $words,
            art: Art::Picture(include_bytes!(concat!("../../assets/stickers/", $file, ".webp"))),
        },)*)*]
    };
}

#[rustfmt::skip]
pub(super) static PICTURES: &[Sticker] = pictures! {
    Reactions {
        "face_with_tears_of_joy_3d" "Laughing" "tawa lol funny haha joy tears nakakatawa"
        "rolling_on_the_floor_laughing_3d" "Rolling laugh" "rofl lmao funny haha tawang tawa gulong"
        "loudly_crying_face_3d" "Crying" "iyak sad cry tears sob umiiyak malungkot lungkot"
        "smiling_face_with_heart-eyes_3d" "Heart eyes" "love crush beautiful wow mahal ganda inlove"
        "star-struck_3d" "Star eyes" "wow amazing idol excited galing bilib"
        "smiling_face_with_sunglasses_3d" "Cool" "sunglasses shades boss swag astig angas"
        "thinking_face_3d" "Thinking" "hmm wonder question isip nagiisip bakit"
        "exploding_head_3d" "Mind blown" "wow shock boom gulat sabog utak"
        "astonished_face_3d" "Shocked" "wow surprised omg gulat nagulat hala"
        "face_screaming_in_fear_3d" "Screaming" "scared fear omg takot sigaw nakakatakot"
        "partying_face_3d" "Party face" "birthday celebrate yay saya masaya handaan kaarawan"
        "face_with_rolling_eyes_3d" "Eye roll" "whatever annoyed irap inis"
        "pleading_face_3d" "Please" "puppy eyes beg cute pakiusap sige awa"
        "winking_face_3d" "Wink" "joke flirt kindat biro"
        "grinning_face_with_smiling_eyes_3d" "Happy" "smile glad joy masaya ngiti saya"
        "grimacing_face_3d" "Awkward" "oops eek cringe hiya nakakahiya ngiwi"
        "melting_face_3d" "Melting" "embarrassed dead tunaw init hiya"
        "hot_face_3d" "Hot" "heat sweat summer init mainit pawis"
        "pouting_face_3d" "Angry" "mad rage red galit inis"
        "shushing_face_3d" "Shh" "quiet secret silence tahimik sikreto lihim"
        "nerd_face_3d" "Nerd" "smart glasses study matalino talino aral"
        "sleeping_face_3d" "Sleeping" "tired bored zzz tulog antok pagod"
        "saluting_face_3d" "Salute" "yes sir respect saludo opo respeto"
        "see-no-evil_monkey_3d" "Cannot look" "monkey shy embarrassed unggoy hiya"
        "clown_face_3d" "Clown" "fool joke payaso loko"
        "skull_3d" "Skull" "dead dying patay bungo"
        "robot_3d" "Robot" "ai machine bot tech"
        "eyes_3d" "Eyes" "look watch see tingin mata abangan"
        "hundred_points_3d" "100" "hundred perfect score full tama perpekto sandaan"
        "fire_3d" "Fire" "apoy flame hot lit burn trending viral sikat mainit"
        "collision_3d" "Boom" "bang explosion hit sabog putok"
        "sparkles_3d" "Sparkles" "shiny magic clean kinang kislap ganda"
        "party_popper_3d" "Party popper" "congrats celebrate tada confetti bati saya"
    }
    Hands {
        "thumbs_up_3d_default" "Like" "thumbs up good ok yes gusto ayos"
        "thumbs_down_3d_default" "Dislike" "thumbs down bad no ayaw pangit"
        "clapping_hands_3d_default" "Clap" "clapping applause bravo palakpak galing"
        "raising_hands_3d_default" "Hooray" "yay praise celebrate yehey saya"
        "folded_hands_3d_default" "Thank you" "thanks salamat pray please dasal pakiusap amen"
        "ok_hand_3d_default" "OK" "okay perfect fine good ayos tama"
        "victory_hand_3d_default" "Peace" "victory two sign kapayapaan panalo"
        "crossed_fingers_3d_default" "Good luck" "hope wish sana swerte"
        "waving_hand_3d_default" "Hello" "hi bye wave kumusta paalam kaway"
        "flexed_biceps_3d_default" "Strong" "muscle gym power lakas malakas kaya"
        "hand_with_index_finger_and_thumb_crossed_3d_default" "Finger heart" "love kpop korean puso mahal"
        "heart_hands_3d_default" "Heart hands" "love puso mahal"
        "index_pointing_at_the_viewer_3d_default" "You" "point viewer ikaw kayo turo"
        "backhand_index_pointing_down_3d_default" "Point down" "below comment link here baba ibaba dito turo"
        "backhand_index_pointing_up_3d_default" "Point up" "above here taas itaas dito turo"
        "backhand_index_pointing_left_3d_default" "Point left" "this side here kaliwa dito turo"
        "backhand_index_pointing_right_3d_default" "Point right" "this side here kanan dito turo"
        "pinching_hand_3d_default" "A little" "small tiny bit konti kaunti liit"
        "handshake_3d" "Deal" "agree partner kasundo kamay usapan"
        "raised_hand_3d_default" "Raised hand" "stop high five wait hinto tigil teka apir"
    }
    Marks {
        "check_mark_button_3d" "Check" "tama yes done correct right oo tapos"
        "cross_mark_3d" "Wrong" "no x bad cross mali hindi ekis"
        "red_exclamation_mark_3d" "Exclamation" "important alert mahalaga pansin"
        "red_question_mark_3d" "Question" "why what ask bakit ano tanong"
        "warning_3d" "Warning" "careful danger babala ingat delikado"
        "prohibited_3d" "Not allowed" "no ban forbidden bawal"
        "bullseye_3d" "Target" "goal aim hit layunin tama"
        "magnifying_glass_tilted_left_3d" "Search" "find zoom look hanap"
        "light_bulb_3d" "Idea" "tip bright think ideya payo ilaw"
        "megaphone_3d" "Announcement" "loud news shout balita anunsyo sigaw"
        "bell_3d" "Bell" "notify ring notification kampana abiso"
        "link_3d" "Link" "chain url bio kadena"
    }
    Hearts {
        "red_heart_3d" "Red heart" "puso heart love mahal pula"
        "pink_heart_3d" "Pink heart" "love puso mahal rosas"
        "purple_heart_3d" "Purple heart" "love puso mahal lila"
        "blue_heart_3d" "Blue heart" "love puso mahal asul bughaw"
        "black_heart_3d" "Black heart" "love dark puso itim"
        "sparkling_heart_3d" "Sparkling heart" "love shiny puso mahal kislap"
        "two_hearts_3d" "Two hearts" "love couple puso mahal magkasintahan"
        "heart_with_arrow_3d" "Cupid" "love arrow valentine heart puso pana"
        "heart_on_fire_3d" "Burning heart" "love fire passion puso apoy"
        "broken_heart_3d" "Broken heart" "sad breakup hurt puso sawi hiwalay"
        "kiss_mark_3d" "Kiss" "lips mwah halik labi"
        "rose_3d" "Rose" "flower romantic bulaklak rosas"
    }
    Food {
        "pizza_3d" "Pizza" "food cheese pagkain"
        "hamburger_3d" "Burger" "hamburger food fast pagkain"
        "french_fries_3d" "Fries" "french potato food patatas pagkain"
        "cooked_rice_3d" "Rice" "kanin food meal ulam bigas"
        "steaming_bowl_3d" "Noodles" "ramen soup hot mami pansit sabaw lugaw"
        "cooking_3d" "Cooking" "egg fry pan recipe luto itlog kusina"
        "poultry_leg_3d" "Chicken" "fried meat manok ulam"
        "hot_beverage_3d" "Coffee" "kape tea hot drink tsaa inumin"
        "bubble_tea_3d" "Milk tea" "boba bubble drink milktea inumin"
        "clinking_beer_mugs_3d" "Cheers" "beer drink party tagay inuman serbesa"
        "birthday_cake_3d" "Birthday cake" "party keyk kaarawan handaan"
        "soft_ice_cream_3d" "Ice cream" "sorbetes dessert sweet matamis"
        "popcorn_3d" "Popcorn" "movie snack drama sine meryenda"
        "mango_3d" "Mango" "fruit summer mangga prutas"
        "hot_pepper_3d" "Chili" "spicy hot pepper sili maanghang"
    }
    Money {
        "money_bag_3d" "Money bag" "pera cash rich yaman kita"
        "money_with_wings_3d" "Flying money" "spend cash gone pera gastos ubos"
        "dollar_banknote_3d" "Cash" "dollar bill money pera"
        "coin_3d" "Coin" "money gold barya pera ginto"
        "money-mouth_face_3d" "Rich" "money face cash mayaman pera kita"
        "credit_card_3d" "Card" "credit pay bank bayad utang"
        "chart_increasing_3d" "Going up" "chart growth profit sales taas kita benta"
        "chart_decreasing_3d" "Going down" "chart loss drop baba lugi bagsak"
        "shopping_bags_3d" "Shopping" "bags buy sale store bili benta tindahan"
        "shopping_cart_3d" "Cart" "shopping buy checkout grocery bili palengke"
        "gem_stone_3d" "Diamond" "gem jewel premium alahas mahalaga"
    }
    School {
        "books_3d" "Books" "read study library libro aklat aral basa"
        "open_book_3d" "Open book" "read story lesson libro aklat basa kwento"
        "pencil_3d" "Pencil" "write draw lapis sulat guhit"
        "memo_3d" "Notes" "memo write list paper sulat tala listahan papel"
        "graduation_cap_3d" "Graduation" "cap graduate tapos moving diploma pagtatapos"
        "backpack_3d" "Backpack" "bag school student eskwela"
        "school_3d" "School" "building class eskwela paaralan klase"
        "brain_3d" "Brain" "smart think mind utak isip talino"
        "microscope_3d" "Science" "microscope lab research agham"
        "spiral_calendar_3d" "Calendar" "date schedule day petsa araw iskedyul"
    }
    Travel {
        "airplane_3d" "Airplane" "fly trip flight eroplano lipad byahe"
        "automobile_3d" "Car" "drive road trip kotse sasakyan byahe"
        "bus_3d" "Bus" "commute ride byahe sakay"
        "auto_rickshaw_3d" "Tricycle" "tuktuk rickshaw ride sakay traysikel"
        "motor_scooter_3d" "Scooter" "motorcycle ride delivery motor motorsiklo"
        "ship_3d" "Ship" "boat cruise sea barko bangka dagat"
        "luggage_3d" "Luggage" "suitcase pack trip maleta bagahe empake"
        "world_map_3d" "Map" "world where trip mapa mundo"
        "round_pushpin_3d" "Location" "place pin here lugar dito saan"
        "beach_with_umbrella_3d" "Beach" "summer sea sand dagat bakasyon baybayin"
        "palm_tree_3d" "Palm tree" "island tropical niyog isla bakasyon"
        "mountain_3d" "Mountain" "hike climb bundok akyat"
        "camping_3d" "Camping" "tent outdoor kampo bundok"
        "house_with_garden_3d" "Home" "house bahay tahanan uwi"
    }
    Seasons {
        "christmas_tree_3d" "Christmas tree" "pasko xmas holiday"
        "santa_claus_3d_default" "Santa" "christmas xmas pasko"
        "glowing_star_3d" "Star" "gold shine bituin tala parol pasko"
        "snowflake_3d" "Snow" "winter cold ice lamig niyebe"
        "fireworks_3d" "Fireworks" "new year celebrate paputok bagong taon"
        "red_envelope_3d" "Red envelope" "ampao angpao chinese new year pera"
        "jack-o-lantern_3d" "Pumpkin" "halloween scary undas kalabasa"
        "ghost_3d" "Ghost" "halloween boo scary multo undas nakakatakot"
        "balloon_3d" "Balloon" "party birthday lobo kaarawan"
        "wrapped_gift_3d" "Gift" "present giveaway free regalo libre aginaldo"
        "sun_3d" "Sun" "summer hot sunny araw init"
        "rainbow_3d" "Rainbow" "color sky bahaghari"
        "cloud_with_rain_3d" "Rain" "ulan bagyo storm weather"
        "sunflower_3d" "Sunflower" "flower spring bulaklak"
    }
    Things {
        "camera_3d" "Camera" "photo picture litrato larawan kuha"
        "movie_camera_3d" "Video" "film record camera bidyo pelikula"
        "clapper_board_3d" "Action" "movie film scene pelikula eksena"
        "studio_microphone_3d" "Microphone" "podcast sing voice mikropono boses kanta"
        "headphone_3d" "Headphones" "music listen kanta musika pakinig"
        "musical_notes_3d" "Music" "song note sound kanta musika tugtog"
        "mobile_phone_3d" "Phone" "cellphone app selpon telepono"
        "laptop_3d" "Laptop" "computer work online trabaho kompyuter"
        "video_game_3d" "Gaming" "controller play game laro"
        "trophy_3d" "Trophy" "panalo winner award champion kampeon"
        "crown_3d" "Crown" "king queen best hari reyna korona"
        "1st_place_medal_3d" "First place" "gold medal winner una ginto panalo"
        "high_voltage_3d" "Lightning" "fast energy power bilis kidlat kuryente"
        "rocket_3d" "Rocket" "launch fast grow lipad bilis angat"
        "hourglass_not_done_3d" "Hourglass" "time wait waiting oras hintay teka"
        "speech_balloon_3d" "Comment" "chat message talk usap komento"
    }
};
