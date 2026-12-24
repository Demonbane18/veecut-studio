//! The icons Studio draws: Phosphor's regular weight, and its filled one for what is selected.
//! `scripts/icons.py NAME` adds one; it writes the list below and the two fonts.

use eframe::egui::{
    self, Align2, Atom, Color32, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2, Vec2,
};

/// One icon, ready to stand in a button or a line of text: `(Icon::PLUS, "Add")`. It takes the
/// colour of the words beside it unless it has a [`tint`](Icon::tint).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Icon {
    code: char,
    filled: bool,
    size: f32,
    tint: Option<Color32>,
}

/// The sizes for an icon in a row of words, a toolbar and a tab.
pub(crate) const ROW: f32 = 16.0;
pub(crate) const TOOLBAR: f32 = 18.0;
pub(crate) const TAB: f32 = 20.0;

impl Icon {
    const fn new(code: char) -> Self {
        Self {
            code,
            filled: false,
            size: ROW,
            tint: None,
        }
    }

    /// The solid drawing, for the selected one of several.
    pub const fn filled(mut self, filled: bool) -> Self {
        self.filled = filled;
        self
    }

    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub const fn tint(mut self, color: Color32) -> Self {
        self.tint = Some(color);
        self
    }

    /// The icon called `name` at Phosphor, as the engine's actions name theirs.
    pub fn named(name: &str) -> Option<Self> {
        let at = ALL.binary_search_by_key(&name, |(name, _)| name).ok()?;
        Some(ALL[at].1)
    }

    /// Draws it around `center`, in `color` unless it has a tint.
    pub fn paint(self, painter: &Painter, center: Pos2, color: Color32) {
        let family = FontFamily::Name(if self.filled { FILL } else { REGULAR }.into());
        painter.text(
            center,
            Align2::CENTER_CENTER,
            self.code,
            FontId::new(self.size, family),
            self.tint.unwrap_or(color),
        );
    }
}

/// Not text, so that a button's name stays its words.
impl From<Icon> for Atom<'_> {
    fn from(icon: Icon) -> Self {
        Atom::paint(Vec2::splat(icon.size), move |ui: &egui::Ui, args| {
            icon.paint(ui.painter(), args.rect.center(), args.fallback_text_color);
        })
    }
}

const REGULAR: &str = "Phosphor";
const FILL: &str = "Phosphor Fill";

pub(crate) fn install(fonts: &mut FontDefinitions) {
    for (name, bytes) in [
        (
            REGULAR,
            &include_bytes!("../assets/fonts/Phosphor/Phosphor.ttf")[..],
        ),
        (
            FILL,
            include_bytes!("../assets/fonts/Phosphor/Phosphor-Fill.ttf"),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
        fonts
            .families
            .insert(FontFamily::Name(name.into()), vec![name.into()]);
    }
}

macro_rules! icons {
    ($($constant:ident $name:literal $code:literal,)*) => {
        impl Icon {
            $(pub const $constant: Self = Self::new($code);)*
        }
        /// By name, in order.
        pub(crate) const ALL: &[(&str, Icon)] = &[$(($name, Icon::$constant),)*];
    };
}

icons! {
    ALIGN_BOTTOM "align-bottom" '\u{e506}',
    ALIGN_CENTER_HORIZONTAL "align-center-horizontal" '\u{e50a}',
    ALIGN_CENTER_VERTICAL "align-center-vertical" '\u{e50c}',
    ALIGN_LEFT "align-left" '\u{e50e}',
    ALIGN_LEFT_SIMPLE "align-left-simple" '\u{eaee}',
    ALIGN_RIGHT "align-right" '\u{e510}',
    ALIGN_RIGHT_SIMPLE "align-right-simple" '\u{eb12}',
    ALIGN_TOP "align-top" '\u{e512}',
    APERTURE "aperture" '\u{e00a}',
    ARROW_CLOCKWISE "arrow-clockwise" '\u{e036}',
    ARROW_COUNTER_CLOCKWISE "arrow-counter-clockwise" '\u{e038}',
    ARROW_DOWN "arrow-down" '\u{e03e}',
    ARROW_FAT_RIGHT "arrow-fat-right" '\u{e52c}',
    ARROW_LEFT "arrow-left" '\u{e058}',
    ARROW_RIGHT "arrow-right" '\u{e06c}',
    ARROW_SQUARE_OUT "arrow-square-out" '\u{e5de}',
    ARROW_U_UP_LEFT "arrow-u-up-left" '\u{e08a}',
    ARROW_U_UP_RIGHT "arrow-u-up-right" '\u{e08c}',
    ARROW_UP "arrow-up" '\u{e08e}',
    ARROW_UP_RIGHT "arrow-up-right" '\u{e092}',
    ARROWS_CLOCKWISE "arrows-clockwise" '\u{e094}',
    ARROWS_HORIZONTAL "arrows-horizontal" '\u{eb06}',
    ARROWS_IN "arrows-in" '\u{e09a}',
    ARROWS_IN_LINE_HORIZONTAL "arrows-in-line-horizontal" '\u{e530}',
    ARROWS_OUT "arrows-out" '\u{e0a2}',
    ARROWS_OUT_CARDINAL "arrows-out-cardinal" '\u{e0a4}',
    ARTICLE "article" '\u{e0a8}',
    AT "at" '\u{e0ac}',
    BOOK_OPEN "book-open" '\u{e0e6}',
    BOOKMARK_SIMPLE "bookmark-simple" '\u{e0ea}',
    BUG_BEETLE "bug-beetle" '\u{e5f6}',
    CAMERA "camera" '\u{e10e}',
    CARET_DOWN "caret-down" '\u{e136}',
    CARET_LEFT "caret-left" '\u{e138}',
    CARET_RIGHT "caret-right" '\u{e13a}',
    CARET_UP "caret-up" '\u{e13c}',
    CHAT_CIRCLE "chat-circle" '\u{e168}',
    CHAT_CIRCLE_DOTS "chat-circle-dots" '\u{e16c}',
    CHAT_CIRCLE_TEXT "chat-circle-text" '\u{e16e}',
    CHECK "check" '\u{e182}',
    CHECK_CIRCLE "check-circle" '\u{e184}',
    CIRCLE "circle" '\u{e18a}',
    CIRCLE_HALF "circle-half" '\u{e18c}',
    CLIPBOARD "clipboard" '\u{e196}',
    CLOCK "clock" '\u{e19a}',
    CLOCK_COUNTER_CLOCKWISE "clock-counter-clockwise" '\u{e1a0}',
    CLOSED_CAPTIONING "closed-captioning" '\u{e1a4}',
    CLOUD_CHECK "cloud-check" '\u{e1b0}',
    CLOUD_WARNING "cloud-warning" '\u{ea98}',
    COINS "coins" '\u{e78e}',
    COPY "copy" '\u{e1ca}',
    COPY_SIMPLE "copy-simple" '\u{e1cc}',
    COPYRIGHT "copyright" '\u{e54a}',
    CORNERS_IN "corners-in" '\u{e1ce}',
    CORNERS_OUT "corners-out" '\u{e1d0}',
    CROP "crop" '\u{e1d4}',
    CROSSHAIR "crosshair" '\u{e1d6}',
    CURSOR_CLICK "cursor-click" '\u{e7c8}',
    DEVICE_MOBILE "device-mobile" '\u{e1e0}',
    DIAMOND "diamond" '\u{e1ec}',
    DOTS_THREE "dots-three" '\u{e1fe}',
    DOTS_THREE_VERTICAL "dots-three-vertical" '\u{e208}',
    DOWNLOAD_SIMPLE "download-simple" '\u{e20c}',
    DROP "drop" '\u{e210}',
    EQUALIZER "equalizer" '\u{ebbc}',
    EXPORT "export" '\u{eaf0}',
    EYE "eye" '\u{e220}',
    EYE_SLASH "eye-slash" '\u{e224}',
    EYEDROPPER "eyedropper" '\u{e568}',
    FAST_FORWARD "fast-forward" '\u{e6a6}',
    FILE "file" '\u{e230}',
    FILE_AUDIO "file-audio" '\u{ea20}',
    FILE_VIDEO "file-video" '\u{ea22}',
    FILM_REEL "film-reel" '\u{e8c0}',
    FILM_SLATE "film-slate" '\u{e8c2}',
    FILM_STRIP "film-strip" '\u{e792}',
    FLAG_BANNER "flag-banner" '\u{e622}',
    FLAG_CHECKERED "flag-checkered" '\u{ea38}',
    FLIP_HORIZONTAL "flip-horizontal" '\u{ed6a}',
    FLIP_VERTICAL "flip-vertical" '\u{ed6c}',
    FLOPPY_DISK "floppy-disk" '\u{e248}',
    FOLDER "folder" '\u{e24a}',
    FOLDER_OPEN "folder-open" '\u{e256}',
    FOLDER_PLUS "folder-plus" '\u{e258}',
    FRAME_CORNERS "frame-corners" '\u{e626}',
    FUNNEL_SIMPLE "funnel-simple" '\u{e268}',
    GAME_CONTROLLER "game-controller" '\u{e26e}',
    GAUGE "gauge" '\u{e628}',
    GEAR_SIX "gear-six" '\u{e272}',
    GLOBE "globe" '\u{e288}',
    GRADUATION_CAP "graduation-cap" '\u{e62c}',
    GRID_FOUR "grid-four" '\u{e296}',
    HAND_POINTING "hand-pointing" '\u{e29a}',
    HAND_WAVING "hand-waving" '\u{e580}',
    HEADPHONES "headphones" '\u{e2a6}',
    HEART "heart" '\u{e2a8}',
    HOUSE "house" '\u{e2c2}',
    IDENTIFICATION_BADGE "identification-badge" '\u{e6f6}',
    IMAGE "image" '\u{e2ca}',
    IMAGES "images" '\u{e836}',
    INFO "info" '\u{e2ce}',
    INTERSECT "intersect" '\u{e2d2}',
    KEY "key" '\u{e2d6}',
    KEYBOARD "keyboard" '\u{e2d8}',
    LIGHTBULB "lightbulb" '\u{e2dc}',
    LIGHTNING "lightning" '\u{e2de}',
    LINE_SEGMENT "line-segment" '\u{e6d2}',
    LINK "link" '\u{e2e2}',
    LINK_BREAK "link-break" '\u{e2e4}',
    LIST "list" '\u{e2f0}',
    LIST_CHECKS "list-checks" '\u{eadc}',
    LOCK_SIMPLE "lock-simple" '\u{e308}',
    LOCK_SIMPLE_OPEN "lock-simple-open" '\u{e30a}',
    MAGIC_WAND "magic-wand" '\u{e6b6}',
    MAGNET "magnet" '\u{e680}',
    MAGNET_STRAIGHT "magnet-straight" '\u{e682}',
    MAGNIFYING_GLASS "magnifying-glass" '\u{e30c}',
    MAGNIFYING_GLASS_MINUS "magnifying-glass-minus" '\u{e30e}',
    MAGNIFYING_GLASS_PLUS "magnifying-glass-plus" '\u{e310}',
    MAP_PIN "map-pin" '\u{e316}',
    MEGAPHONE "megaphone" '\u{e324}',
    MICROPHONE "microphone" '\u{e326}',
    MICROPHONE_STAGE "microphone-stage" '\u{e75c}',
    MINUS "minus" '\u{e32a}',
    MONITOR "monitor" '\u{e32e}',
    MONITOR_PLAY "monitor-play" '\u{e58c}',
    MUSIC_NOTE "music-note" '\u{e33c}',
    MUSIC_NOTES "music-notes" '\u{e340}',
    MUSIC_NOTES_PLUS "music-notes-plus" '\u{eb7c}',
    NEWSPAPER "newspaper" '\u{e344}',
    NOTE "note" '\u{e348}',
    PAINT_BRUSH "paint-brush" '\u{e6f0}',
    PAINT_BUCKET "paint-bucket" '\u{e392}',
    PALETTE "palette" '\u{e6c8}',
    PAPER_PLANE_RIGHT "paper-plane-right" '\u{e396}',
    PATH "path" '\u{e39c}',
    PAUSE "pause" '\u{e39e}',
    PENCIL_SIMPLE "pencil-simple" '\u{e3b4}',
    PERSON_SIMPLE_RUN "person-simple-run" '\u{e730}',
    PERSON_SIMPLE_WALK "person-simple-walk" '\u{e73a}',
    PLAY "play" '\u{e3d0}',
    PLUGS_CONNECTED "plugs-connected" '\u{eb5a}',
    PLUS "plus" '\u{e3d4}',
    PRESENTATION_CHART "presentation-chart" '\u{e656}',
    PROHIBIT "prohibit" '\u{e3de}',
    PUSH_PIN "push-pin" '\u{e3e2}',
    PUZZLE_PIECE "puzzle-piece" '\u{e596}',
    QUESTION "question" '\u{e3e8}',
    QUOTES "quotes" '\u{e660}',
    RECORD "record" '\u{e3ee}',
    RECTANGLE "rectangle" '\u{e3f0}',
    REPEAT "repeat" '\u{e3f6}',
    REWIND "rewind" '\u{e6a8}',
    ROBOT "robot" '\u{e762}',
    SCISSORS "scissors" '\u{eae0}',
    SEAL_CHECK "seal-check" '\u{e606}',
    SELECTION "selection" '\u{e69a}',
    SELECTION_ALL "selection-all" '\u{e746}',
    SHAPES "shapes" '\u{ec5e}',
    SHARE_NETWORK "share-network" '\u{e408}',
    SHIELD_CHECK "shield-check" '\u{e40c}',
    SKIP_BACK "skip-back" '\u{e5a4}',
    SKIP_FORWARD "skip-forward" '\u{e5a6}',
    SLIDERS_HORIZONTAL "sliders-horizontal" '\u{e434}',
    SMILEY "smiley" '\u{e436}',
    SNOWFLAKE "snowflake" '\u{e5aa}',
    SORT_ASCENDING "sort-ascending" '\u{e444}',
    SPEAKER_HIGH "speaker-high" '\u{e44a}',
    SPEAKER_LOW "speaker-low" '\u{e44c}',
    SPEAKER_SLASH "speaker-slash" '\u{e45a}',
    SQUARE "square" '\u{e45e}',
    SQUARES_FOUR "squares-four" '\u{e464}',
    STACK "stack" '\u{e466}',
    STAR "star" '\u{e46a}',
    STICKER "sticker" '\u{e5ac}',
    STOP "stop" '\u{e46c}',
    SUBTITLES "subtitles" '\u{e1a8}',
    SUN "sun" '\u{e472}',
    TELEVISION "television" '\u{e754}',
    TEXT_AA "text-aa" '\u{e6ee}',
    TEXT_ALIGN_CENTER "text-align-center" '\u{e480}',
    TEXT_ALIGN_LEFT "text-align-left" '\u{e484}',
    TEXT_ALIGN_RIGHT "text-align-right" '\u{e486}',
    TEXT_B "text-b" '\u{e5be}',
    TEXT_COLUMNS "text-columns" '\u{ec96}',
    TEXT_H "text-h" '\u{e6ba}',
    TEXT_ITALIC "text-italic" '\u{e5c0}',
    TEXT_STRIKETHROUGH "text-strikethrough" '\u{e5c2}',
    TEXT_T "text-t" '\u{e48a}',
    TEXT_UNDERLINE "text-underline" '\u{e5c4}',
    THERMOMETER "thermometer" '\u{e5c6}',
    TIMER "timer" '\u{e492}',
    TRANSLATE "translate" '\u{e4a2}',
    TRASH "trash" '\u{e4a6}',
    TRAY "tray" '\u{e4aa}',
    TRIANGLE "triangle" '\u{e4b0}',
    UPLOAD_SIMPLE "upload-simple" '\u{e4c0}',
    USER "user" '\u{e4c2}',
    USER_FOCUS "user-focus" '\u{e6fc}',
    VIBRATE "vibrate" '\u{e4d8}',
    VIDEO_CAMERA "video-camera" '\u{e4da}',
    WARNING "warning" '\u{e4e0}',
    WARNING_CIRCLE "warning-circle" '\u{e4e2}',
    WAVEFORM "waveform" '\u{e802}',
    WIFI_SLASH "wifi-slash" '\u{e4f2}',
    X "x" '\u{e4f6}',
    X_SQUARE "x-square" '\u{e4fa}',
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_drawing_in_both_weights_and_is_found_by_name() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for family in [REGULAR, FILL] {
                let font = FontId::new(ROW, FontFamily::Name(family.into()));
                for (name, icon) in ALL {
                    let drawn = ui.fonts_mut(|fonts| fonts.has_glyph(&font, icon.code));
                    assert!(drawn, "{name} in {family}");
                    assert_eq!(Icon::named(name), Some(*icon));
                }
            }
        });
        output.drop_without_applying_deltas();
        assert_eq!(Icon::named("no-such-icon"), None);
    }
}
