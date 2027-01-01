//! The project file: one JSON document per edit, shared by the CLI, the MCP server, the desktop
//! editor and coding agents. Times are seconds (f64) on the project timeline unless a field says
//! otherwise; positions and sizes are fractions of the canvas (0..1) so one project renders at any
//! output size.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize, Serializer, ser::SerializeStruct};

const LEGACY_PROJECT_VERSION: u32 = 1;
const COMPOSITING_PROJECT_VERSION: u32 = 2;
const ANCHORED_NOTES_VERSION: u32 = 3;
const STYLE_SOURCES_VERSION: u32 = 4;
const EDITOR_PROJECT_VERSION: u32 = 5;
/// With [`Project::hidden`]: an older build would show what is covered.
pub const PROJECT_VERSION: u32 = 6;
pub const PROJECT_FILE: &str = "project.json";
pub(crate) const MAX_MOTION_KEYS: usize = 64;
/// Largest canvas side in pixels. Every frame is drawn in memory at the canvas size; VeeCut's own
/// canvases are presets of at most 1920, and the editor's size fields stop at 8192.
const MAX_CANVAS_SIDE: u32 = 8192;
/// Clip speeds a render can use. At 0.02 and below the audio mix never finishes; the slowest
/// speed VeeCut itself sets is the editor's 0.1, the fastest 16.
const SPEEDS: std::ops::RangeInclusive<f64> = 0.05..=16.0;
/// Where every timeline ends at the latest: 24 hours in. Far longer than any edit, and far short
/// of the times ffmpeg cannot parse (an item at 1e300 s reached it as an 18-digit number).
const MAX_TIMELINE: f64 = 24.0 * 60.0 * 60.0;

/// The kind of video being edited. Each kind has a recipe (pipeline) and a workflow skill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VideoKind {
    /// Reels, TikTok, Shorts: vertical talking head under 3 minutes.
    #[default]
    TalkingHeadShort,
    /// YouTube or Facebook feed talking head, horizontal or 4:5.
    TalkingHeadLong,
    /// Screen recording tutorial or software demo.
    Tutorial,
    /// Podcast or interview with two or more speakers.
    Podcast,
    /// Long video cut into vertical short clips.
    Clips,
    /// Vlog or B-roll montage cut to music.
    Vlog,
    /// Faceless explainer: narration with text and images.
    Explainer,
    /// Product promo or launch film.
    Promo,
    /// Music or lyric video.
    MusicVideo,
    /// Talking head cut into a fast documentary: found footage on most lines, the speaker's face
    /// between runs, a click on every change (idea from NextPhase Editor V1).
    Documentary,
}

impl VideoKind {
    pub const ALL: &'static [Self] = &[
        Self::TalkingHeadShort,
        Self::TalkingHeadLong,
        Self::Tutorial,
        Self::Podcast,
        Self::Clips,
        Self::Vlog,
        Self::Explainer,
        Self::Promo,
        Self::MusicVideo,
        Self::Documentary,
    ];

    /// Kebab-case name used on the command line and in workflow file names.
    pub fn slug(self) -> &'static str {
        match self {
            VideoKind::TalkingHeadShort => "talking-head-short",
            VideoKind::TalkingHeadLong => "talking-head-long",
            VideoKind::Tutorial => "tutorial",
            VideoKind::Podcast => "podcast",
            VideoKind::Clips => "clips",
            VideoKind::Vlog => "vlog",
            VideoKind::Explainer => "explainer",
            VideoKind::Promo => "promo",
            VideoKind::MusicVideo => "music-video",
            VideoKind::Documentary => "documentary",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VideoKind::TalkingHeadShort => "Talking head, short (Reels, TikTok, Shorts)",
            VideoKind::TalkingHeadLong => "Talking head, long (YouTube, Facebook feed)",
            VideoKind::Tutorial => "Screen recording tutorial",
            VideoKind::Podcast => "Podcast or interview",
            VideoKind::Clips => "Long video to short clips",
            VideoKind::Vlog => "Vlog or B-roll montage",
            VideoKind::Explainer => "Faceless explainer",
            VideoKind::Promo => "Product promo",
            VideoKind::MusicVideo => "Music or lyric video",
            VideoKind::Documentary => "Documentary edit (talking head with found footage)",
        }
    }

    /// Accepts the kebab-case slug or the snake_case JSON name.
    pub fn from_slug(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase().replace('_', "-");
        Self::ALL.iter().copied().find(|k| k.slug() == s)
    }
}

impl fmt::Display for VideoKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

/// An sRGB color written as `#RRGGBB` or `#RRGGBBAA` in JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const YELLOW: Color = Color::rgb(0xFF, 0xD4, 0x00);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color { r, g, b, a }
    }

    pub fn with_alpha(self, a: u8) -> Self {
        Color { a, ..self }
    }

    pub fn parse(s: &str) -> Result<Self> {
        let hex = s.trim().trim_start_matches('#');
        // Byte slicing below is only safe on ASCII; anything else is not hex anyway.
        if !hex.is_ascii() {
            bail!("color {s:?} has a character that is not hexadecimal");
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16);
        let parsed = match hex.len() {
            6 => (byte(0), byte(2), byte(4), Ok(255)),
            8 => (byte(0), byte(2), byte(4), byte(6)),
            _ => bail!("color {s:?} must look like #RRGGBB or #RRGGBBAA"),
        };
        match parsed {
            (Ok(r), Ok(g), Ok(b), Ok(a)) => Ok(Color { r, g, b, a }),
            _ => bail!("color {s:?} has a character that is not hexadecimal"),
        }
    }
}

impl TryFrom<String> for Color {
    type Error = anyhow::Error;
    fn try_from(s: String) -> Result<Self> {
        Color::parse(&s)
    }
}

impl From<Color> for String {
    fn from(c: Color) -> String {
        c.to_string()
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.a == 255 {
            write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            write!(
                f,
                "#{:02X}{:02X}{:02X}{:02X}",
                self.r, self.g, self.b, self.a
            )
        }
    }
}

impl JsonSchema for Color {
    fn schema_name() -> Cow<'static, str> {
        "Color".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "pattern": "^#[0-9a-fA-F]{6}([0-9a-fA-F]{2})?$",
            "description": "sRGB color, #RRGGBB or #RRGGBBAA"
        })
    }
}

/// A point in normalized coordinates: (0,0) is the top-left corner, (1,1) the bottom-right.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const CENTER: Point = Point { x: 0.5, y: 0.5 };
    pub const fn new(x: f32, y: f32) -> Self {
        Point { x, y }
    }
}

/// A rectangle in normalized canvas coordinates (top-left corner plus size).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const FULL: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
}

/// Output frame size, frame rate and background color.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    #[serde(default = "default_background")]
    pub background: Color,
    /// What shows where the picture does not reach: letterbox bars, or around a main clip that
    /// was made smaller. None shows `background`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Backdrop>,
}

/// A backdrop behind the main picture, instead of one flat color.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    /// The picture itself, enlarged to fill the canvas and blurred.
    Blur {
        /// 0 is barely soft; at 1 only the colors are left.
        amount: f32,
    },
    /// A picture that fills the canvas.
    Image {
        /// Asset id of the picture.
        asset: String,
    },
    /// Two colors running into each other.
    Gradient {
        from: Color,
        to: Color,
        /// Direction in degrees, as in a shape's gradient.
        #[serde(default)]
        angle: f32,
    },
}

fn default_background() -> Color {
    Color::BLACK
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Canvas {
            width,
            height,
            fps: 30.0,
            background: Color::BLACK,
            backdrop: None,
        }
    }
    /// 9:16, 1080x1920: Reels, TikTok, Shorts.
    pub fn vertical() -> Self {
        Canvas::new(1080, 1920)
    }
    /// 16:9, 1920x1080: YouTube.
    pub fn landscape() -> Self {
        Canvas::new(1920, 1080)
    }
    /// 4:5, 1080x1350: Facebook and Instagram feed.
    pub fn portrait() -> Self {
        Canvas::new(1080, 1350)
    }
    /// 1:1, 1080x1080.
    pub fn square() -> Self {
        Canvas::new(1080, 1080)
    }

    /// The shapes people post in, each with what it is called everywhere.
    pub const SHAPES: [(&str, &str); 4] = [
        ("9:16", "TikTok and Reels"),
        ("16:9", "YouTube"),
        ("4:5", "Feed"),
        ("1:1", "Square"),
    ];

    /// Accepts `9:16`, `16:9`, `4:5`, `1:1`, or the words vertical, landscape/horizontal,
    /// portrait/feed and square.
    pub fn from_aspect(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "9:16" | "vertical" | "reel" | "reels" | "shorts" | "tiktok" => Some(Self::vertical()),
            "16:9" | "landscape" | "horizontal" | "youtube" => Some(Self::landscape()),
            "4:5" | "portrait" | "feed" | "facebook" => Some(Self::portrait()),
            "1:1" | "square" => Some(Self::square()),
            _ => None,
        }
    }

    pub fn aspect_name(&self) -> String {
        fn gcd(a: u32, b: u32) -> u32 {
            if b == 0 { a } else { gcd(b, a % b) }
        }
        let g = gcd(self.width, self.height).max(1);
        format!("{}:{}", self.width / g, self.height / g)
    }

    /// Duration of one frame in seconds.
    pub fn frame(&self) -> f64 {
        1.0 / self.fps
    }

    /// Snap a time to the nearest frame boundary.
    pub fn snap(&self, t: f64) -> f64 {
        (t * self.fps).round() / self.fps
    }
}

/// Color look applied to every video and image layer before graphics are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LookPreset {
    #[default]
    Natural,
    Warm,
    Cool,
    BlackWhite,
    TealOrange,
    Vivid,
    Matte,
}

/// A look preset plus fine adjustments. Adjustments run from -1 to 1 (vignette 0 to 1) and add
/// to whatever the preset does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Look {
    #[serde(default)]
    pub preset: LookPreset,
    #[serde(default)]
    pub brightness: f32,
    #[serde(default)]
    pub contrast: f32,
    #[serde(default)]
    pub saturation: f32,
    #[serde(default)]
    pub temperature: f32,
    #[serde(default)]
    pub vignette: f32,
    /// A ready-made filter over the whole edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
}

/// A ready-made color look and how much of it shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Filter {
    pub look: FilterLook,
    /// 0 leaves the picture as it is, 1 is the full filter.
    #[serde(default = "one_f32")]
    pub amount: f32,
}

impl Filter {
    /// The asset id of the LUT file this filter reads, if it is one.
    pub fn lut(&self) -> Option<&str> {
        match &self.look {
            FilterLook::Lut { asset } => Some(asset),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilterLook {
    /// Neutral whites, open shadows and a little more color.
    Clean,
    /// Lighter all over, with airy shadows.
    Bright,
    /// Late-afternoon gold.
    Golden,
    /// Orange highlights over purple shadows.
    Sunset,
    /// A soft pink tint, kind to skin.
    Rosy,
    /// Creamy orange with gentle contrast.
    Peach,
    /// Pale green shadows and clean whites.
    Mint,
    /// Blue and teal water tones.
    Ocean,
    /// Cold, pale blue.
    Arctic,
    /// Deep greens and earthy shadows.
    Forest,
    /// Film stock: soft highlights, slightly green shadows.
    Film,
    /// Washed out, with blacks lifted to gray.
    Faded,
    /// Yellowed, like an old print.
    Vintage,
    /// A nineties snapshot: strong color with a magenta cast.
    Nineties,
    /// Hard black and white.
    Noir,
    /// Soft black and white with bright grays.
    Silver,
    /// Deep contrast and muted color.
    Drama,
    /// Teal shadows and warm skin, like a movie.
    Cinema,
    /// Dark blue, as if shot by moonlight.
    Night,
    /// Light, low-contrast candy colors.
    Pastel,
    /// The colors of a `.cube` file.
    Lut {
        /// Asset id of the file; its kind is `lut`.
        asset: String,
    },
}

impl FilterLook {
    /// The built-in looks. `Lut` is not here because it needs a file.
    pub const ALL: &'static [Self] = &[
        Self::Clean,
        Self::Bright,
        Self::Golden,
        Self::Sunset,
        Self::Rosy,
        Self::Peach,
        Self::Mint,
        Self::Ocean,
        Self::Arctic,
        Self::Forest,
        Self::Film,
        Self::Faded,
        Self::Vintage,
        Self::Nineties,
        Self::Noir,
        Self::Silver,
        Self::Drama,
        Self::Cinema,
        Self::Night,
        Self::Pastel,
    ];

    /// What a person calls it in a sentence: "Golden filter", "Black and white".
    pub fn words(&self) -> String {
        match self {
            Self::Noir | Self::Silver => "Black and white".into(),
            look => format!("{} filter", look.label()),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Clean => "Clean",
            Self::Bright => "Bright",
            Self::Golden => "Golden",
            Self::Sunset => "Sunset",
            Self::Rosy => "Rosy",
            Self::Peach => "Peach",
            Self::Mint => "Mint",
            Self::Ocean => "Ocean",
            Self::Arctic => "Arctic",
            Self::Forest => "Forest",
            Self::Film => "Film",
            Self::Faded => "Faded",
            Self::Vintage => "Vintage",
            Self::Nineties => "Nineties",
            Self::Noir => "Noir",
            Self::Silver => "Silver",
            Self::Drama => "Drama",
            Self::Cinema => "Cinema",
            Self::Night => "Night",
            Self::Pastel => "Pastel",
            Self::Lut { .. } => "Color file",
        }
    }
}

/// Final audio mix settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AudioMix {
    /// Integrated loudness target in LUFS. -14 suits Reels, TikTok, YouTube and Facebook.
    #[serde(default = "default_lufs")]
    pub target_lufs: f32,
    /// True-peak ceiling in dBTP.
    #[serde(default = "default_true_peak")]
    pub true_peak_db: f32,
    /// How many dB music marked `duck` drops while someone speaks.
    #[serde(default = "default_duck")]
    pub duck_db: f32,
    /// High-pass and gentle noise reduction on the main track's voice.
    #[serde(default = "yes")]
    pub voice_cleanup: bool,
}

fn default_lufs() -> f32 {
    -14.0
}
fn default_true_peak() -> f32 {
    -1.0
}
fn default_duck() -> f32 {
    12.0
}
fn yes() -> bool {
    true
}
fn one() -> f64 {
    1.0
}
fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn one_f32() -> f32 {
    1.0
}

impl Default for AudioMix {
    fn default() -> Self {
        AudioMix {
            target_lufs: default_lufs(),
            true_peak_db: default_true_peak(),
            duck_db: default_duck(),
            voice_cleanup: true,
        }
    }
}

/// How captions on the captions track are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaptionMode {
    /// One word at a time, popping in.
    WordPop,
    /// A short phrase on screen; the word being spoken is highlighted.
    #[default]
    Highlight,
    /// A short phrase on screen; emphasis words sit in colored pills.
    Pills,
    /// Full-sentence subtitles, no animation.
    Subtitle,
    /// Small words appear one by one in their final places as they are said, and the line clears
    /// when it ends. Emphasis words switch to the serif accent face (documentary style).
    Reveal,
    /// No captions.
    Off,
}

impl CaptionMode {
    pub const ALL: &'static [Self] = &[
        Self::WordPop,
        Self::Highlight,
        Self::Pills,
        Self::Subtitle,
        Self::Reveal,
        Self::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::WordPop => "Word pop",
            Self::Highlight => "Highlight",
            Self::Pills => "Pills",
            Self::Subtitle => "Subtitle",
            Self::Reveal => "Reveal",
            Self::Off => "Off",
        }
    }
}

/// Project-wide caption style. Sizes are fractions of the canvas height.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CaptionStyle {
    #[serde(default)]
    pub mode: CaptionMode,
    /// Font family name; see `veecut fonts` for the bundled ones.
    #[serde(default = "default_caption_font")]
    pub font: String,
    /// Text height as a fraction of the canvas height.
    #[serde(default = "default_caption_size")]
    pub size: f32,
    #[serde(default = "default_caption_color")]
    pub color: Color,
    /// Color of the spoken word (highlight mode) or of emphasis words and pills.
    #[serde(default = "default_caption_highlight")]
    pub highlight: Color,
    /// Outline width as a fraction of the font size. 0 turns the outline off.
    #[serde(default = "default_caption_stroke")]
    pub stroke: f32,
    #[serde(default = "yes")]
    pub shadow: bool,
    /// Every caption sits in one dark box with a thin light edge, so it reads on black, white
    /// and busy footage alike (Herk Edit Kit's house look).
    #[serde(default)]
    pub boxed: bool,
    /// On light pictures the words turn dark ink with a soft light halo, instead of getting a
    /// dark box behind them (documentary style).
    #[serde(default)]
    pub ink_on_light: bool,
    #[serde(default = "yes")]
    pub uppercase: bool,
    /// Vertical center of the caption block as a fraction of the canvas height
    /// (0.25 upper third, 0.5 middle, 0.75 lower third).
    #[serde(default = "default_caption_position")]
    pub position: f32,
    /// The user chose `position` by hand: every page stays there, also over a face or a title.
    /// Without it a page that would cover one moves to a free place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed: bool,
    /// Most words shown at once (WordPop shows one regardless).
    #[serde(default = "default_caption_words")]
    pub max_words: u8,
    /// Most characters per line before wrapping.
    #[serde(default = "default_caption_chars")]
    pub max_chars: u16,
}

fn default_caption_font() -> String {
    "Montserrat".into()
}
fn default_caption_size() -> f32 {
    0.045
}
fn default_caption_color() -> Color {
    Color::WHITE
}
fn default_caption_highlight() -> Color {
    Color::YELLOW
}
fn default_caption_stroke() -> f32 {
    0.12
}
fn default_caption_position() -> f32 {
    0.70
}
fn default_caption_words() -> u8 {
    3
}
fn default_caption_chars() -> u16 {
    20
}

impl Default for CaptionStyle {
    fn default() -> Self {
        CaptionStyle {
            mode: CaptionMode::default(),
            font: default_caption_font(),
            size: default_caption_size(),
            color: default_caption_color(),
            highlight: default_caption_highlight(),
            stroke: default_caption_stroke(),
            shadow: true,
            boxed: false,
            ink_on_light: false,
            uppercase: true,
            position: default_caption_position(),
            fixed: false,
            max_words: default_caption_words(),
            max_chars: default_caption_chars(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Video,
    Audio,
    Image,
    /// A `.cube` color file. Filters read it; it never plays on a track.
    Lut,
}

/// What an asset is for. Recipes and the editor use it to pick tracks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetRole {
    /// The main recording.
    #[default]
    Source,
    /// Cutaway footage shown over the main track.
    Broll,
    Music,
    Sfx,
    /// A separate voice-over or microphone track.
    Voice,
    Image,
    Logo,
    /// Where the person is in another video: what a clip's `mask` shows. Not shown on its own.
    Mask,
}

/// A media file the project uses. The file is never modified.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Asset {
    pub id: String,
    /// Relative to the project folder, or absolute.
    pub path: PathBuf,
    pub kind: AssetKind,
    #[serde(default)]
    pub role: AssetRole,
    /// Seconds; 0 for images.
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: f64,
    #[serde(default)]
    pub has_audio: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// The magnetic main track: clips play back to back with no gaps. Exactly one, first.
    Main,
    /// Video and images over the main track (B-roll, picture in picture, screenshots).
    Overlay,
    /// Titles, hooks, cards and callouts.
    Text,
    /// Word-timed captions.
    Captions,
    /// Music, sound effects, voice-over.
    Audio,
}

impl TrackKind {
    pub fn is_visual(self) -> bool {
        !matches!(self, TrackKind::Audio)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Track {
    pub id: String,
    pub kind: TrackKind,
    pub name: String,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub hidden: bool,
    /// Studio refuses to change this track's items by hand. Ops still can, and edits on the main
    /// track still move them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    #[serde(default)]
    pub items: Vec<Item>,
}

/// Anything placed on a track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Item {
    pub id: String,
    /// Timeline start in seconds. On the main track this is computed; edit the order instead.
    pub start: f64,
    /// Timeline duration in seconds.
    pub duration: f64,
    /// Keyframed transform. On an adjustment layer, opacity sets the effect mix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<Motion>,
    /// Effects run in order on the item's pixels, or on the picture beneath an adjustment layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "Blend::is_normal")]
    pub blend: Blend,
    /// Items with the same group name move, duplicate and delete together in Studio. Ops change
    /// one item at a time whatever its group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(flatten)]
    pub body: ItemBody,
}

impl Item {
    pub fn new(id: impl Into<String>, start: f64, duration: f64, body: ItemBody) -> Self {
        Self {
            id: id.into(),
            start,
            duration,
            motion: None,
            effects: Vec::new(),
            blend: Blend::Normal,
            group: None,
            body,
        }
    }

    fn has_compositing(&self) -> bool {
        self.motion.is_some() || !self.effects.is_empty() || !self.blend.is_normal()
    }

    /// Whether the item uses something format 5 added. Variants are compared by position: each
    /// enum lists what format 5 added after its older variants.
    fn needs_v5(&self, track: TrackKind) -> bool {
        self.group.is_some()
            // Older builds refuse these on a main clip and tell the user to edit the file.
            || (track == TrackKind::Main && self.has_compositing())
            || self.blend as u8 > Blend::Overlay as u8
            || self
                .effects
                .iter()
                .any(|effect| effect.fx as u8 > Fx::Posterize as u8)
            || match &self.body {
                ItemBody::Clip(clip) => clip.needs_v5(),
                ItemBody::Text(text) => {
                    text.anim_loop != LoopAnim::None
                        || text.anim_secs.is_some()
                        || text.style.shadow.is_some()
                        || [text.anim_in, text.anim_out]
                            .iter()
                            .any(|&anim| anim as u8 > Anim::Wipe as u8)
                }
                ItemBody::Shape(shape) => {
                    shape.kind as u8 > ShapeKind::Line as u8 || shape.anim.is_some()
                }
                ItemBody::Caption(_) | ItemBody::Adjust(_) => false,
            }
    }

    pub fn end(&self) -> f64 {
        self.start + self.duration
    }
    pub fn contains(&self, t: f64) -> bool {
        t >= self.start && t < self.end()
    }
    pub fn clip(&self) -> Option<&Clip> {
        match &self.body {
            ItemBody::Clip(c) => Some(c),
            _ => None,
        }
    }
    pub fn clip_mut(&mut self) -> Option<&mut Clip> {
        match &mut self.body {
            ItemBody::Clip(c) => Some(c),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
// Most items are clips, so a boxed one would cost an allocation and save no memory.
#[allow(clippy::large_enum_variant)]
pub enum ItemBody {
    Clip(Clip),
    Text(Text),
    Caption(Caption),
    Shape(Shape),
    Adjust(Adjust),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Motion {
    /// Sorted by resolved time. The first and last poses hold beyond the keyed interval.
    pub keys: Vec<Key>,
    /// Pivot in the item's own box. The center is (0.5, 0.5).
    #[serde(default = "center")]
    pub origin: Point,
    /// Use canvas fractions for the pivot instead of item fractions.
    #[serde(default)]
    pub canvas_origin: bool,
}

fn center() -> Point {
    Point::CENTER
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            origin: Point::CENTER,
            canvas_origin: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Key {
    /// Seconds from the item start; negative values count backward from the item end.
    pub t: f64,
    /// Horizontal offset as a fraction of the canvas width.
    #[serde(default)]
    pub x: f32,
    /// Vertical offset as a fraction of the canvas height.
    #[serde(default)]
    pub y: f32,
    #[serde(default = "one_f32")]
    pub scale: f32,
    #[serde(default = "one_f32")]
    pub scale_x: f32,
    /// Rotation in degrees.
    #[serde(default)]
    pub rotate: f32,
    #[serde(default = "one_f32")]
    pub opacity: f32,
    /// Fraction of stroke or text revealed, or progress of a left-to-right clip wipe.
    #[serde(default = "one_f32")]
    pub reveal: f32,
    /// Easing into this key from the previous one.
    #[serde(default)]
    pub ease: Ease,
}

impl Key {
    pub(crate) fn time(self, duration: f64) -> f64 {
        if self.t < 0.0 {
            duration + self.t
        } else {
            self.t
        }
    }
}

impl Default for Key {
    fn default() -> Self {
        Self {
            t: 0.0,
            x: 0.0,
            y: 0.0,
            scale: 1.0,
            scale_x: 1.0,
            rotate: 0.0,
            opacity: 1.0,
            reveal: 1.0,
            ease: Ease::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    Linear,
    In,
    #[default]
    Out,
    InOut,
    Back,
    Expo,
    Step,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Add,
    Overlay,
    // Since format 5 (`Item::needs_v5` goes by the order).
    /// Keeps whichever is darker, channel by channel.
    Darken,
    /// Keeps whichever is lighter, channel by channel.
    Lighten,
    /// Brightens the picture below until it glows.
    ColorDodge,
    /// Darkens and saturates the picture below.
    ColorBurn,
    /// Strong contrast: light parts screen, dark parts multiply.
    HardLight,
    /// Gentle contrast, like a soft lamp.
    SoftLight,
    /// Subtracts one from the other, so matching parts turn black.
    Difference,
    /// Like difference, with less contrast.
    Exclusion,
    /// This layer's hue on the picture below.
    Hue,
    /// This layer's color strength on the picture below.
    Saturation,
    /// This layer's hue and color strength on the light and dark below.
    Color,
    /// This layer's light and dark on the colors below.
    Luminosity,
}

impl Blend {
    pub const ALL: &'static [Self] = &[
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Add,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::ColorDodge,
        Self::ColorBurn,
        Self::HardLight,
        Self::SoftLight,
        Self::Difference,
        Self::Exclusion,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Add => "Add",
            Self::Overlay => "Overlay",
            Self::Darken => "Darken",
            Self::Lighten => "Lighten",
            Self::ColorDodge => "Color dodge",
            Self::ColorBurn => "Color burn",
            Self::HardLight => "Hard light",
            Self::SoftLight => "Soft light",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Color => "Color",
            Self::Luminosity => "Luminosity",
        }
    }

    fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
}

/// Ordered effect parameters. Each effect uses the fields listed by `Fx::params`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Effect {
    pub fx: Fx,
    #[serde(default = "one_f32")]
    pub amount: f32,
    /// Fraction of the canvas height, with meaning set by the effect. 0 is its usual size.
    #[serde(default)]
    pub size: f32,
    /// Updates per second. 0 is the effect's usual speed, for the older ones every frame.
    #[serde(default)]
    pub speed: f32,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default)]
    pub seed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Fx {
    /// Blurs pixels. Amount mixes the blur in; size is its radius.
    Blur,
    /// Adds seeded film noise. Amount sets strength, size sets grain pitch, speed sets refresh rate.
    Grain,
    /// Mixes a color tint into the image. Amount sets the mix, color sets the tint.
    Tone,
    /// Jitters position. Amount sets the mix, size sets maximum offset, speed sets refresh rate.
    Shake,
    /// Varies exposure. Amount sets variation, speed sets the refresh rate, seed sets the pattern.
    Flicker,
    /// Blooms bright pixels. Amount sets strength, size sets radius, color tints the glow.
    Glow,
    /// Offsets color channels. Amount mixes the result in; size sets the offset.
    RgbSplit,
    /// Darkens repeating horizontal lines. Amount sets contrast; size sets line pitch.
    Scanlines,
    /// Draws luminance edges and hatching. Amount mixes it in, size sets line weight, speed sets boil rate.
    Sketch,
    /// Reduces tonal levels. Higher amounts produce fewer levels.
    Posterize,
    // Since format 5 (`Item::needs_v5` goes by the order).
    /// An old video tape: colors smear sideways and a noisy band rolls through. Speed sets how
    /// many times a second it comes by, seed the pattern.
    Vhs,
    /// Bulges the middle of the picture, like a very wide lens.
    Fisheye,
    /// Shows the left half reflected onto the right half.
    Mirror,
    /// Streaks the picture outward from its center. Size sets how long the streaks are at the edge.
    ZoomBlur,
    /// Colored light drifts across the picture, warm orange unless color says otherwise. Speed
    /// sets how many times a second it passes.
    LightLeak,
    /// Specks and hairs, like a dusty film print. Size sets the largest speck, speed how often
    /// they change.
    Dust,
    /// Two colors only: shadows turn deep navy and highlights take color, warm cream without one.
    Duotone,
    /// Prints the picture as dots. Size sets the distance between dots.
    Halftone,
    /// Bars across the top and bottom, like a widescreen film. Size sets the height of each bar;
    /// they are black unless color says otherwise.
    Bars,
    /// The picture bumps larger on a steady beat, by a tenth at full amount. Speed sets the beats
    /// per second.
    Pulse,
    /// Darkens the picture and lights up its edges. Size sets how far the glow spreads; the edges
    /// keep the picture's own colors unless color says otherwise.
    Neon,
    /// Hides detail behind square blocks. Size sets the block.
    Mosaic,
    /// Darkens the corners.
    Vignette,
    /// Makes edges crisper.
    Sharpen,
    /// Evens out skin: blotches, pimples and shine get weaker, while pores, eyes, lips, hair and
    /// everything that is not skin stay as they are. Half strength is the usual.
    SmoothSkin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamField {
    Amount,
    Size,
    Speed,
    Color,
    Seed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamValue {
    Number(f64),
    Color(Option<Color>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Param {
    pub field: ParamField,
    pub label: &'static str,
    /// Inclusive range for numeric fields; color fields have no numeric range.
    pub range: Option<(f64, f64)>,
    pub default: ParamValue,
}

impl Param {
    const fn number(field: ParamField, label: &'static str, max: f64, default: f64) -> Self {
        Self {
            field,
            label,
            range: Some((0.0, max)),
            default: ParamValue::Number(default),
        }
    }
}

impl Fx {
    pub const ALL: &'static [Self] = &[
        Self::Blur,
        Self::Grain,
        Self::Tone,
        Self::Shake,
        Self::Flicker,
        Self::Glow,
        Self::RgbSplit,
        Self::Scanlines,
        Self::Sketch,
        Self::Posterize,
        Self::Vhs,
        Self::Fisheye,
        Self::Mirror,
        Self::ZoomBlur,
        Self::LightLeak,
        Self::Dust,
        Self::Duotone,
        Self::Halftone,
        Self::Bars,
        Self::Pulse,
        Self::Neon,
        Self::Mosaic,
        Self::Vignette,
        Self::Sharpen,
        Self::SmoothSkin,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Blur => "Blur",
            Self::Grain => "Grain",
            Self::Tone => "Tone",
            Self::Shake => "Shake",
            Self::Flicker => "Flicker",
            Self::Glow => "Glow",
            Self::RgbSplit => "RGB split",
            Self::Scanlines => "Scanlines",
            Self::Sketch => "Sketch",
            Self::Posterize => "Posterize",
            Self::Vhs => "VHS",
            Self::Fisheye => "Fisheye",
            Self::Mirror => "Mirror",
            Self::ZoomBlur => "Zoom blur",
            Self::LightLeak => "Light leak",
            Self::Dust => "Dust",
            Self::Duotone => "Duotone",
            Self::Halftone => "Halftone",
            Self::Bars => "Bars",
            Self::Pulse => "Pulse",
            Self::Neon => "Neon",
            Self::Mosaic => "Mosaic",
            Self::Vignette => "Vignette",
            Self::Sharpen => "Sharpen",
            Self::SmoothSkin => "Smooth skin",
        }
    }

    pub fn params(self) -> &'static [Param] {
        use ParamField::*;

        const STRENGTH: Param = Param::number(Amount, "Strength", 1.0, 1.0);
        const BLUR: Param = Param::number(Size, "Size", 0.1, 0.01);
        const GLOW: Param = Param::number(Size, "Size", 0.1, 0.02);
        const PITCH: Param = Param::number(Size, "Size", 0.05, 0.0015);
        const LINES: Param = Param::number(Size, "Size", 0.05, 0.006);
        const JOLT: Param = Param::number(Size, "Size", 0.1, 0.025);
        const OFFSET: Param = Param::number(Size, "Size", 0.1, 0.008);
        // 0 is every frame of the video.
        const RATE: Param = Param::number(Speed, "Speed", 120.0, 0.0);
        const RANDOM_SEED: Param = Param::number(Seed, "Seed", u32::MAX as f64, 0.0);
        const LINE_WEIGHT: Param = Param::number(Size, "Size", 0.02, 0.003);
        const TINT: Param = Param {
            field: Color,
            label: "Tint",
            range: None,
            default: ParamValue::Color(None),
        };
        // Since format 5: at most three settings each, under the same few names. The effects
        // that have a random pattern take a seed as well, which nobody needs to choose.
        const COLOR: Param = Param {
            label: "Color",
            ..TINT
        };
        const STREAKS: Param = Param::number(Size, "Size", 0.3, 0.08);
        const ROLL: Param = Param::number(Speed, "Speed", 2.0, 0.25);
        const DRIFT: Param = Param::number(Speed, "Speed", 2.0, 0.2);
        const SPECKS: Param = Param::number(Size, "Size", 0.02, 0.004);
        const FILM_RATE: Param = Param::number(Speed, "Speed", 30.0, 12.0);
        const DOTS: Param = Param::number(Size, "Size", 0.05, 0.012);
        const BAR: Param = Param::number(Size, "Size", 0.4, 0.12);
        const BEAT: Param = Param::number(Speed, "Speed", 10.0, 2.0);
        const SPREAD: Param = Param::number(Size, "Size", 0.05, 0.01);
        const BLOCK: Param = Param::number(Size, "Size", 0.2, 0.03);
        const SKIN: Param = Param::number(Amount, "Strength", 1.0, 0.5);

        match self {
            Self::Blur => &[STRENGTH, BLUR],
            Self::Grain => &[STRENGTH, PITCH, RATE, RANDOM_SEED],
            Self::Tone => &[STRENGTH, TINT],
            Self::Shake => &[STRENGTH, JOLT, RATE, RANDOM_SEED],
            Self::Flicker => &[STRENGTH, RATE, RANDOM_SEED],
            Self::Glow => &[STRENGTH, GLOW, TINT],
            Self::RgbSplit => &[STRENGTH, OFFSET],
            Self::Scanlines => &[STRENGTH, LINES],
            Self::Sketch => &[STRENGTH, LINE_WEIGHT, RATE],
            Self::Posterize => &[STRENGTH],
            Self::Vhs => &[STRENGTH, ROLL],
            Self::Fisheye | Self::Mirror | Self::Vignette | Self::Sharpen => &[STRENGTH],
            Self::ZoomBlur => &[STRENGTH, STREAKS],
            Self::LightLeak => &[STRENGTH, DRIFT, COLOR],
            Self::Dust => &[STRENGTH, SPECKS, FILM_RATE],
            Self::Duotone => &[STRENGTH, COLOR],
            Self::Halftone => &[STRENGTH, DOTS],
            Self::Bars => &[STRENGTH, BAR, COLOR],
            Self::Pulse => &[STRENGTH, BEAT],
            Self::Neon => &[STRENGTH, SPREAD, COLOR],
            Self::Mosaic => &[STRENGTH, BLOCK],
            Self::SmoothSkin => &[SKIN],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Shape {
    pub kind: ShapeKind,
    /// None fills the canvas.
    #[serde(default)]
    pub frame: Option<Rect>,
    #[serde(default)]
    pub fill: Option<Fill>,
    #[serde(default)]
    pub stroke: Option<Stroke>,
    /// Rectangle corner radius as a fraction of the canvas height.
    #[serde(default)]
    pub radius: f32,
    /// How it comes in, leaves and moves while it is there. A wipe draws an outline along its way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim: Option<Animate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    /// A rectangle; `radius` rounds its corners.
    Rect,
    /// An ellipse, or a circle in a square frame.
    Ellipse,
    /// A straight line across the middle of its frame; it needs a stroke.
    Line,
    // Since format 5 (`Item::needs_v5` goes by the order).
    /// A block arrow pointing right.
    Arrow,
    /// A five-pointed star.
    Star,
    /// A triangle with its point up.
    Triangle,
    /// A heart.
    Heart,
    /// A speech bubble with its tail at the lower left.
    Bubble,
    /// A check mark.
    Tick,
}

impl ShapeKind {
    pub const ALL: &'static [Self] = &[
        Self::Rect,
        Self::Ellipse,
        Self::Line,
        Self::Arrow,
        Self::Star,
        Self::Triangle,
        Self::Heart,
        Self::Bubble,
        Self::Tick,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rect => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Star => "Star",
            Self::Triangle => "Triangle",
            Self::Heart => "Heart",
            Self::Bubble => "Bubble",
            Self::Tick => "Tick",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Fill {
    Color(Color),
    Gradient {
        from: Color,
        to: Color,
        /// Direction in degrees for a linear gradient.
        #[serde(default)]
        angle: f32,
        #[serde(default)]
        radial: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Stroke {
    pub color: Color,
    /// Width as a fraction of the canvas height.
    pub width: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Adjust {
    /// None applies to the entire picture below.
    #[serde(default)]
    pub frame: Option<Rect>,
}

/// The id of the track with the moving background of a video without a camera. It goes with a
/// gradient behind the clips of the main track, has no length of its own, its shapes are round in
/// every canvas, and nobody picks it up by accident.
pub const SCENERY: &str = "background";

/// How a picture fills its frame when the aspect ratios differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Fill the frame and crop the overflow around `focus`.
    #[default]
    Cover,
    /// Show the whole picture, letterboxed.
    Contain,
}

impl Fit {
    pub const ALL: &'static [Self] = &[Self::Cover, Self::Contain];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cover => "Cover (fill and crop)",
            Self::Contain => "Contain (letterbox)",
        }
    }
}

/// A camera move inside a clip: punch-in when `ease` is 0, a smooth push otherwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Zoom {
    /// Seconds from the clip's timeline start. Negative when the zoom began before the clip.
    pub at: f64,
    pub duration: f64,
    /// 1.0 is no zoom; 1.12 is a typical punch-in.
    pub scale: f32,
    /// Point to zoom toward, in source picture coordinates. Defaults to the clip's focus.
    #[serde(default)]
    pub focus: Option<Point>,
    /// Seconds to ramp into the zoom (and out of it at the end). 0 = instant punch-in.
    #[serde(default)]
    pub ease: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    /// Blend from the previous clip; the clips overlap by the duration.
    Crossfade,
    /// Dip through black.
    Dip,
    /// A quick white flash. On an overlay clip: a white box the size of its frame.
    Flash,
    /// Inverted frames on both sides of the cut: a chapter entry or a hard turn.
    Negative,
    /// A few frames of sliced, colour-split datamosh landing on this clip.
    Glitch,
    /// A 3x3 grid whose panes switch to this clip one per frame in a shuffled order, each pane
    /// a white box for one frame first.
    Tiles,
    /// This clip opens out of focus and racks sharp.
    Focus,
    /// The previous picture zooms out faster and faster over its last frames, then this clip
    /// cuts in.
    Whip,
    /// Resolves from large nearest-colour blocks to sharp in six steps.
    Pixelate,
    // Since format 5 (`Clip::needs_v5` goes by the order).
    /// Dip through white.
    FadeWhite,
    /// The previous picture melts out of focus and this clip sharpens out of it.
    Blur,
    /// This clip comes in from the right and pushes the previous picture out to the left.
    SlideLeft,
    /// This clip comes in from the left and pushes the previous picture out to the right.
    SlideRight,
    /// This clip comes in from below and pushes the previous picture out at the top.
    SlideUp,
    /// This clip comes in from above and pushes the previous picture out at the bottom.
    SlideDown,
    /// A straight edge sweeps from left to right and uncovers this clip.
    Wipe,
    /// This clip opens in a growing circle.
    Circle,
    /// The previous picture parts in the middle and this clip shows between the halves.
    Split,
    /// The camera rushes into the previous picture and lands on this clip.
    ZoomIn,
    /// The camera pulls back out of the previous picture and lands on this clip.
    ZoomOut,
    /// The picture whirls around once and settles on this clip.
    Spin,
    /// The camera jolts on the cut and steadies.
    Shake,
    /// Warm light floods the picture on the cut and clears.
    LightLeak,
}

impl TransitionKind {
    pub const ALL: &'static [Self] = &[
        Self::Crossfade,
        Self::Dip,
        Self::Flash,
        Self::Negative,
        Self::Glitch,
        Self::Tiles,
        Self::Focus,
        Self::Whip,
        Self::Pixelate,
        Self::FadeWhite,
        Self::Blur,
        Self::SlideLeft,
        Self::SlideRight,
        Self::SlideUp,
        Self::SlideDown,
        Self::Wipe,
        Self::Circle,
        Self::Split,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::Spin,
        Self::Shake,
        Self::LightLeak,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Crossfade => "Crossfade",
            Self::Dip => "Dip to black",
            Self::Flash => "Flash",
            Self::Negative => "Negative",
            Self::Glitch => "Glitch",
            Self::Tiles => "Tiles",
            Self::Focus => "Focus",
            Self::Whip => "Whip",
            Self::Pixelate => "Pixelate",
            Self::FadeWhite => "Fade to white",
            Self::Blur => "Blur",
            Self::SlideLeft => "Slide left",
            Self::SlideRight => "Slide right",
            Self::SlideUp => "Slide up",
            Self::SlideDown => "Slide down",
            Self::Wipe => "Wipe",
            Self::Circle => "Circle",
            Self::Split => "Split",
            Self::ZoomIn => "Zoom in",
            Self::ZoomOut => "Zoom out",
            Self::Spin => "Spin",
            Self::Shake => "Shake",
            Self::LightLeak => "Light leak",
        }
    }
}

/// How a clip comes in. On the main track it is a transition from the previous clip; on an
/// overlay track it is how the clip enters over the picture below it (crossfade fades it in,
/// flash is a white box in its frame, tiles reveal it pane by pane). Only crossfade overlaps the
/// previous main-track clip; the others are cut effects whose `duration` is the effect length.
/// `TransitionKind::usual_length` has the length for each kind. Moves that show both clips, dips
/// and fades have the cut in their middle; the clip that is not playing there is held still.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: f64,
}

/// A per-clip colour treatment, so every piece of found material looks like part of one film.
/// The speaker's own camera normally has none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TreatLook {
    /// The picture as it is, with a little contrast and colour push.
    #[default]
    Natural,
    /// Split tone: teal shadows and cream highlights, partly desaturated. Places, buildings.
    Teal,
    /// Hard black and white with deep contrast. Documents, prices, archive, a serious beat.
    Mono,
    /// Gentle black and white with lifted blacks for an editorial paper look.
    SoftMono,
    /// Amber and sepia. Fire, money, history.
    Warm,
    /// Cold steel blue. Technology, night, distance.
    Cold,
    /// A photographic negative. Flashes and strobe images.
    Invert,
}

impl TreatLook {
    pub const ALL: &'static [Self] = &[
        Self::Natural,
        Self::Teal,
        Self::Mono,
        Self::SoftMono,
        Self::Warm,
        Self::Cold,
        Self::Invert,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "Natural",
            Self::Teal => "Teal",
            Self::Mono => "Mono",
            Self::SoftMono => "Soft mono",
            Self::Warm => "Warm",
            Self::Cold => "Cold",
            Self::Invert => "Invert",
        }
    }
}

/// Turns one band of hues into another hue ("the red one, then the green one").
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Recolor {
    /// Start of the hue band in degrees (0 red, 120 green, 240 blue). `from` above `to` wraps
    /// through red.
    pub from: f32,
    /// End of the hue band in degrees.
    pub to: f32,
    /// The hue the band becomes, in degrees.
    pub target: f32,
}

/// Colour treatment for one clip, applied to its own picture before it is composited.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Treatment {
    #[serde(default)]
    pub look: TreatLook,
    /// Strength (0 to 1) of a printed dot screen in the shadows, so stock stills look less stock.
    #[serde(default)]
    pub halftone: f32,
    /// Darkening toward the edges, 0 to 1.
    #[serde(default)]
    pub vignette: f32,
    /// Nearest-colour block size as a fraction of canvas height; 0 disables pixelation.
    #[serde(default)]
    pub pixelate: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recolor: Option<Recolor>,
}

/// Tells the person in a clip from what is behind them, to take the background away or blur it. The
/// mask is a video in the shape of the clip's asset, as bright as a pixel is the person's; it is
/// framed exactly like the clip. Mask time = the clip's source time minus `offset`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Mask {
    /// Asset id of the mask video.
    pub asset: String,
    /// Source time in the clip's asset where the mask video starts.
    #[serde(default)]
    pub offset: f64,
    /// Width of a white sticker edge around the cut-out, as a fraction of the canvas height.
    #[serde(default)]
    pub outline: f32,
    /// Keeps the background and blurs it: just above 0 it is barely soft, at 1 only its colors are
    /// left. At 0 the background is gone.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub blur: f32,
}

/// One clip's own color, on top of the project look. Everything runs from -1 to 1 with 0 as shot,
/// except `sharpen` and `fade`, which run from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Tune {
    pub brightness: f32,
    pub contrast: f32,
    /// -1 is black and white.
    pub saturation: f32,
    /// Blue below 0, orange above.
    pub temperature: f32,
    /// Green below 0, magenta above.
    pub tint: f32,
    /// The bright parts only: below 0 brings back a washed-out sky.
    pub highlights: f32,
    /// The dark parts only: above 0 opens them up.
    pub shadows: f32,
    /// Crisper edges.
    pub sharpen: f32,
    /// Lifts black to gray, like a faded print.
    pub fade: f32,
}

/// Shows only the part of a clip inside a shape. It is measured in the clip's own box, so it
/// moves, turns and grows with the clip.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ShapeMask {
    pub kind: MaskShape,
    /// Middle of the shape, in fractions of the clip's box.
    pub center: Point,
    /// Fraction of the box's width, up to 2.
    pub width: f32,
    /// Fraction of the box's height, up to 2.
    pub height: f32,
    /// Degrees.
    pub rotate: f32,
    /// 0 is a hard edge, 1 the softest.
    pub feather: f32,
    /// Shows the part outside the shape instead.
    pub invert: bool,
}

impl Default for ShapeMask {
    fn default() -> Self {
        ShapeMask {
            kind: MaskShape::default(),
            center: Point::CENTER,
            width: 0.8,
            height: 0.8,
            rotate: 0.0,
            feather: 0.0,
            invert: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaskShape {
    /// Round where `width` and `height` are the same on screen, an oval otherwise.
    #[default]
    Circle,
    Rect,
    /// A straight strip right across the clip, `height` thick. `width` is not used.
    Band,
    /// Everything above a straight line through `center`. The sizes are not used.
    Half,
    Heart,
    /// A five-pointed star.
    Star,
}

impl MaskShape {
    pub const ALL: &'static [Self] = &[
        Self::Circle,
        Self::Rect,
        Self::Band,
        Self::Half,
        Self::Heart,
        Self::Star,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Circle => "Circle",
            Self::Rect => "Rectangle",
            Self::Band => "Band",
            Self::Half => "Half",
            Self::Heart => "Heart",
            Self::Star => "Star",
        }
    }
}

/// Green screen: one color of the clip turns see-through.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ColorKey {
    /// The color to remove. The default is the green of a studio screen.
    pub color: Color,
    /// How far from `color` still counts, 0 to 1.
    pub similarity: f32,
    /// Softness of the edge, 0 to 1.
    pub smooth: f32,
    /// How much of the color's glow to take off the subject, 0 to 1.
    pub spill: f32,
}

impl Default for ColorKey {
    fn default() -> Self {
        ColorKey {
            color: Color::rgb(0, 177, 64),
            similarity: 0.4,
            smooth: 0.1,
            spill: 0.5,
        }
    }
}

/// How a clip's voice sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VoiceFx {
    /// Lower, like a big man.
    Deep,
    /// Higher, like a cartoon.
    High,
    Robot,
    /// Thin, like a phone call.
    Phone,
    /// Loud and harsh, like a street protest.
    Megaphone,
    /// Narrow and crackly, like an old radio.
    Radio,
    /// Each word repeats once or twice.
    Echo,
    /// A long, hollow echo.
    Cave,
    /// Dull and wobbly.
    Underwater,
}

impl VoiceFx {
    pub const ALL: &'static [Self] = &[
        Self::Deep,
        Self::High,
        Self::Robot,
        Self::Phone,
        Self::Megaphone,
        Self::Radio,
        Self::Echo,
        Self::Cave,
        Self::Underwater,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Deep => "Deep",
            Self::High => "High",
            Self::Robot => "Robot",
            Self::Phone => "Phone",
            Self::Megaphone => "Megaphone",
            Self::Radio => "Radio",
            Self::Echo => "Echo",
            Self::Cave => "Cave",
            Self::Underwater => "Underwater",
        }
    }
}

/// How a clip, picture or sticker comes in, leaves and moves while it is there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Animate {
    /// `typewriter` on a picture looks like `wipe`.
    pub enter: Anim,
    pub exit: Anim,
    /// Keeps going between coming in and leaving.
    pub repeat: LoopAnim,
    /// Seconds that coming in and leaving each take, 0.1 to 3.
    pub seconds: f64,
    /// Seconds for one round of `repeat`, 0.2 to 10.
    pub loop_seconds: f64,
}

impl Default for Animate {
    fn default() -> Self {
        Animate {
            enter: Anim::None,
            exit: Anim::None,
            repeat: LoopAnim::None,
            seconds: 0.5,
            loop_seconds: 1.2,
        }
    }
}

impl Animate {
    /// Whether it has anything to do.
    pub fn moves(&self) -> bool {
        self.enter != Anim::None || self.exit != Anim::None || self.repeat != LoopAnim::None
    }

    fn validate(&self, at: &str, owner: &str) -> Result<()> {
        in_range(at, owner, "anim/seconds", self.seconds as f32, 0.1..=3.0)?;
        let round = self.loop_seconds as f32;
        in_range(at, owner, "anim/loop_seconds", round, 0.2..=10.0)
    }
}

/// Slow pan and zoom over a still image (or a video).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KenBurns {
    pub from_scale: f32,
    pub to_scale: f32,
    #[serde(default)]
    pub from_focus: Option<Point>,
    #[serde(default)]
    pub to_focus: Option<Point>,
    /// Ease scale and focus with quintic smootherstep; false preserves linear motion.
    #[serde(default)]
    pub smooth: bool,
    /// Retained portion of the original motion after a trim or split.
    #[serde(default = "full_motion_phase")]
    pub phase: [f32; 2],
}

fn full_motion_phase() -> [f32; 2] {
    [0.0, 1.0]
}

impl KenBurns {
    pub(crate) fn progress(&self, t: f64) -> f32 {
        let t = self.phase[0] as f64 + (self.phase[1] - self.phase[0]) as f64 * t.clamp(0.0, 1.0);
        if self.smooth {
            (t * t * t * (t * (t * 6.0 - 15.0) + 10.0)) as f32
        } else {
            t as f32
        }
    }

    pub(crate) fn retain_phase(&mut self, from: f64, to: f64) {
        let [start, end] = self.phase;
        let at = |t: f64| start + (end - start) * t.clamp(0.0, 1.0) as f32;
        self.phase = [at(from), at(to)];
    }
}

/// A piece of an asset placed on the timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Clip {
    pub asset: String,
    /// Where in the source file the clip starts, in seconds.
    #[serde(default)]
    pub src_in: f64,
    /// Playback speed. The clip covers `duration * speed` seconds of source.
    #[serde(default = "one")]
    pub speed: f64,
    /// Linear gain: 1.0 unchanged, 0.5 about -6 dB.
    #[serde(default = "one_f32")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "one_f32")]
    pub opacity: f32,
    #[serde(default)]
    pub fit: Fit,
    /// Subject center in the source picture; cover crops and zooms keep it in frame.
    #[serde(default)]
    pub focus: Option<Point>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zooms: Vec<Zoom>,
    /// Placement on the canvas for overlay tracks. None fills the canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<Rect>,
    /// Corner radius of `frame`, as a fraction of the canvas width.
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    /// What the clip before it would lend to its crossfade was cut out. That clip then stands
    /// still on its last picture while the two blend, and is silent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over_still: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ken_burns: Option<KenBurns>,
    /// Audio tracks: lower this clip while someone speaks (music beds).
    #[serde(default)]
    pub duck: bool,
    /// Colour treatment of this clip's own picture (documentary grades).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<Treatment>,
    /// Cut the clip out along a mask video (the speaker in front of a changing world).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
    /// Quarter turns to the right, 0 to 3, for footage filmed on its side. The picture is turned
    /// before it is fitted and mirrored; `focus`, `crop` and zooms still count in it as filmed.
    #[serde(default, skip_serializing_if = "upright")]
    pub turn: u8,
    /// Mirror left and right.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip_x: bool,
    /// Turn the picture upside down.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip_y: bool,
    /// The part of the source picture to use, in source fractions, at least 0.05 wide and high.
    /// `focus`, zooms and `ken_burns` still count in the whole source picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Rect>,
    /// This clip's own color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tune: Option<Tune>,
    /// A ready-made filter on this clip only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
    /// Cut the clip to a shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<ShapeMask>,
    /// Green screen: make one color see-through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<ColorKey>,
    /// Overlay tracks: play this clip's own sound too. Clips on the main and audio tracks always do.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub heard: bool,
    /// Voice clean-up for this clip, 0 off to 1 strong. None follows the project's `voice_cleanup`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<f32>,
    /// Change how the voice sounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<VoiceFx>,
    /// How the clip comes in, leaves and moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim: Option<Animate>,
}

fn upright(turn: &u8) -> bool {
    *turn == 0
}

impl Clip {
    pub fn new(asset: impl Into<String>, src_in: f64) -> Self {
        Clip {
            asset: asset.into(),
            src_in,
            speed: 1.0,
            volume: 1.0,
            muted: false,
            opacity: 1.0,
            fit: Fit::Cover,
            focus: None,
            zooms: Vec::new(),
            frame: None,
            radius: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            transition: None,
            over_still: false,
            ken_burns: None,
            duck: false,
            grade: None,
            mask: None,
            turn: 0,
            flip_x: false,
            flip_y: false,
            crop: None,
            tune: None,
            filter: None,
            shape: None,
            key: None,
            heard: false,
            clean: None,
            voice: None,
            anim: None,
        }
    }

    /// Whether its mask lets what is below it show through.
    pub fn cut_out(&self) -> bool {
        self.mask.as_ref().is_some_and(|mask| mask.blur <= 0.0)
    }

    /// See [`Item::needs_v5`].
    fn needs_v5(&self) -> bool {
        self.turn != 0
            || self.over_still
            || self.flip_x
            || self.mask.as_ref().is_some_and(|mask| mask.blur > 0.0)
            || self.flip_y
            || self.crop.is_some()
            || self.tune.is_some()
            || self.filter.is_some()
            || self.shape.is_some()
            || self.key.is_some()
            || self.heard
            || self.clean.is_some()
            || self.voice.is_some()
            || self.anim.is_some()
            || self
                .transition
                .as_ref()
                .is_some_and(|tr| tr.kind as u8 > TransitionKind::Pixelate as u8)
    }

    /// Source seconds covered by a clip of this timeline duration.
    pub fn src_len(&self, duration: f64) -> f64 {
        duration * self.speed
    }

    pub fn src_out(&self, duration: f64) -> f64 {
        self.src_in + self.src_len(duration)
    }

    /// Crossfade overlap with the previous main-track clip, in seconds.
    pub fn overlap(&self) -> f64 {
        match &self.transition {
            Some(Transition {
                kind: TransitionKind::Crossfade,
                duration,
            }) => duration.max(0.0),
            _ => 0.0,
        }
    }
}

/// Built-in looks for text items. The graphics engine owns how each one looks and moves.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TextPreset {
    /// Big text in the first seconds that tells viewers why to keep watching.
    Hook,
    /// Large centered title.
    Title,
    /// A rounded card with a short line or two.
    #[default]
    Card,
    /// Name and role in the lower third.
    LowerThird,
    /// A label with an arrow or box pointing at something on screen.
    Callout,
    /// A big number or step counter ("1", "STEP 2/5", "$0").
    Counter,
    /// A small pill-shaped tag.
    Label,
    /// A pull quote.
    Quote,
    /// Bullet list; one line per `\n`, revealed one by one.
    List,
    /// One or two words slammed full screen.
    Kinetic,
    /// End card call to action.
    Cta,
    /// The stressed word of a line: big white sans that blurs in (documentary).
    Keyword,
    /// A chapter name or a proper title in italic serif with a chrome fill and a drop shadow.
    Chapter,
    /// One shocking word in red serif capitals that cuts on hard. Once or twice a minute at most.
    Shock,
    /// A small word alone on a black frame: "nothing", "no one", a beat of silence.
    BlackCard,
    /// A huge red word behind the speaker. It is drawn under the overlay tracks, so a cut-out of
    /// the speaker on an overlay track stands in front of it.
    Mega,
    /// Dark text over an accent highlighter band that wipes in over 0.35 seconds.
    Marker,
    /// Twelve-segment story progress bar, with optional text as its label.
    Meter,
    /// Glyphs without a backing box, shadow, or default animation.
    Plain,
}

impl TextPreset {
    pub const ALL: &'static [Self] = &[
        Self::Hook,
        Self::Title,
        Self::Card,
        Self::LowerThird,
        Self::Callout,
        Self::Counter,
        Self::Label,
        Self::Quote,
        Self::List,
        Self::Kinetic,
        Self::Cta,
        Self::Keyword,
        Self::Chapter,
        Self::Shock,
        Self::BlackCard,
        Self::Mega,
        Self::Marker,
        Self::Meter,
        Self::Plain,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hook => "Hook",
            Self::Title => "Title",
            Self::Card => "Card",
            Self::LowerThird => "Name tag",
            Self::Callout => "Callout",
            Self::Counter => "Counter",
            Self::Label => "Label",
            Self::Quote => "Quote",
            Self::List => "List",
            Self::Kinetic => "One word",
            Self::Cta => "End card",
            Self::Keyword => "Keyword",
            Self::Chapter => "Chapter",
            Self::Shock => "Shock",
            Self::BlackCard => "On black",
            Self::Mega => "Behind you",
            Self::Marker => "Marker",
            Self::Meter => "Meter",
            Self::Plain => "Plain",
        }
    }

    /// What a new text of this kind starts with. A name tag and an end card stand on the picture
    /// without a box; the dark one their preset has is for the edits that were made with it.
    pub fn new_style(self) -> TextStyle {
        match self {
            Self::LowerThird | Self::Cta => TextStyle::unboxed(),
            _ => TextStyle::default(),
        }
    }

    /// Default entrance for `add_text`. Display words and native animated devices cut on hard.
    pub fn default_anim(self) -> Anim {
        match self {
            TextPreset::Shock
            | TextPreset::BlackCard
            | TextPreset::Mega
            | TextPreset::Marker
            | TextPreset::Meter
            | TextPreset::Plain => Anim::None,
            _ => Anim::Fade,
        }
    }
}

/// How something comes in. Leaving plays the same move backwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Anim {
    /// Is simply there.
    None,
    /// Fades in.
    #[default]
    Fade,
    /// Pops up to size, a little too far at first.
    Pop,
    /// Slides up into place.
    SlideUp,
    /// Slides down into place.
    SlideDown,
    /// Slides to the left into place.
    SlideLeft,
    /// Slides to the right into place.
    SlideRight,
    /// Is typed out from the first letter to the last.
    Typewriter,
    /// Is uncovered from left to right.
    Wipe,
    // Since format 5 (`Item::needs_v5` goes by the order).
    /// Grows into place.
    ZoomIn,
    /// Starts too large and settles.
    ZoomOut,
    /// Turns into place.
    Spin,
    /// Comes into focus.
    Blur,
    /// Drops in and bounces to rest.
    Bounce,
    /// Turns over like a card.
    Flip,
}

impl Anim {
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::Fade,
        Self::Pop,
        Self::SlideUp,
        Self::SlideDown,
        Self::SlideLeft,
        Self::SlideRight,
        Self::Typewriter,
        Self::Wipe,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::Spin,
        Self::Blur,
        Self::Bounce,
        Self::Flip,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Fade => "Fade",
            Self::Pop => "Pop",
            Self::SlideUp => "Slide up",
            Self::SlideDown => "Slide down",
            Self::SlideLeft => "Slide left",
            Self::SlideRight => "Slide right",
            Self::Typewriter => "Typewriter",
            Self::Wipe => "Wipe",
            Self::ZoomIn => "Zoom in",
            Self::ZoomOut => "Zoom out",
            Self::Spin => "Spin",
            Self::Blur => "Blur",
            Self::Bounce => "Bounce",
            Self::Flip => "Flip",
        }
    }
}

/// A small move that repeats for as long as something is on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoopAnim {
    /// Stays still.
    #[default]
    None,
    /// Swells and shrinks a little.
    Pulse,
    /// Drifts up and down.
    Float,
    /// Rocks from side to side.
    Wiggle,
    /// Keeps turning.
    Spin,
    /// Goes on and off.
    Blink,
    /// Trembles.
    Shake,
}

impl LoopAnim {
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::Pulse,
        Self::Float,
        Self::Wiggle,
        Self::Spin,
        Self::Blink,
        Self::Shake,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Pulse => "Pulse",
            Self::Float => "Float",
            Self::Wiggle => "Wiggle",
            Self::Spin => "Spin",
            Self::Blink => "Blink",
            Self::Shake => "Shake",
        }
    }

    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

/// Optional overrides on top of a text preset. Sizes are fractions of the canvas height.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TextStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Second color: highlighted words (`*like this*` in the text), arrows, pills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<Color>,
    /// Box or card color behind the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    /// Outline width as a fraction of the font size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uppercase: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    /// Extra spacing between glyphs in em.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking: Option<f32>,
    /// Font weight, from 1 to 1000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    /// A shadow under the letters. None is the preset's. `plain` text, which has only its letters,
    /// also shows `stroke` and `background` once this is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<bool>,
}

impl TextStyle {
    /// Letters that read on any picture by their outline and shadow, without a box.
    pub fn unboxed() -> Self {
        Self {
            background: Some(Color::BLACK.with_alpha(0)),
            stroke: Some(0.09),
            ..Self::default()
        }
    }
}

/// On-screen text. Wrap words in `*asterisks*` to draw them in the accent color.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Text {
    pub text: String,
    #[serde(default)]
    pub preset: TextPreset,
    #[serde(default, skip_serializing_if = "is_default_style")]
    pub style: TextStyle,
    /// Center of the text block. None uses the preset's place, kept inside platform safe zones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Point>,
    #[serde(default)]
    pub anim_in: Anim,
    #[serde(default)]
    pub anim_out: Anim,
    /// A move that repeats while the text is on screen.
    #[serde(default, skip_serializing_if = "LoopAnim::is_none")]
    pub anim_loop: LoopAnim,
    /// Seconds that coming in and leaving each take, 0.1 to 3. None is 0.3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_secs: Option<f64>,
}

fn is_default_style(s: &TextStyle) -> bool {
    *s == TextStyle::default()
}

/// One page of captions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Caption {
    pub words: Vec<Word>,
}

/// A spoken word. Times are seconds from the caption item's start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
    /// Drawn in the highlight color or a pill: numbers, names, key ideas.
    #[serde(default)]
    pub emphasis: bool,
}

/// A note pinned to a moment, for example an editing note from the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Marker {
    pub at: f64,
    pub note: String,
    #[serde(default)]
    pub done: bool,
    /// Canvas fractions of the original annotation, if it marked a region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<Rect>,
    /// Targets at capture time. IDs may no longer resolve after subsequent edits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
    /// The words a note of the first cut is about. VeeCut keeps the times in the note right while
    /// the edit changes, and takes the note away when none of them plays any more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<HeardWord>,
}

/// A word, or a few that belong together, at their time in a recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HeardWord {
    /// Asset id of the recording.
    pub asset: String,
    /// Seconds into it.
    pub at: f64,
    pub text: String,
}

/// The largest face found in a source picture at one moment, as a box in fractions of the picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FaceSample {
    /// Source seconds.
    pub t: f64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Text on the screen of recordings that is covered in the video. `veecut do hide_text` reads the
/// recordings and writes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Hidden {
    /// `names`, `links`, `handles`, `emails`, `numbers`, or a text as it is on the screen.
    pub what: Vec<String>,
    /// The places by asset id, for every recording that was read. Each is six whole numbers: from
    /// and to in milliseconds of the recording, then left, top, width and height in ten thousandths
    /// of its picture. A semicolon ends it.
    #[serde(default, with = "packed")]
    #[schemars(with = "BTreeMap<String, String>")]
    pub spots: BTreeMap<String, Vec<Spot>>,
}

/// A place in a recording's picture, in fractions of it, for some seconds of the recording.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub from: f64,
    pub to: f64,
    pub place: Rect,
}

/// Thousands of spots as one line for each recording: pretty JSON would take ten for each spot.
mod packed {
    use super::{BTreeMap, Deserialize, Rect, Serialize, Spot};
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(
        spots: &BTreeMap<String, Vec<Spot>>,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        let pack = |spot: &Spot| {
            let (from, until) = ((spot.from * 1e3).floor(), (spot.to * 1e3).ceil());
            let Rect { x, y, w, h } = spot.place;
            let [x, y, w, h] = [x, y, w, h].map(|v| (v * 1e4).round());
            format!("{from} {until} {x} {y} {w} {h};")
        };
        let all: BTreeMap<&str, String> = (spots.iter())
            .map(|(id, spots)| (id.as_str(), spots.iter().map(pack).collect()))
            .collect();
        all.serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        from: D,
    ) -> Result<BTreeMap<String, Vec<Spot>>, D::Error> {
        let unpack = |text: &str| {
            let numbers: Option<Vec<i64>> = text
                .split_whitespace()
                .map(|number| number.parse().ok())
                .collect();
            let [from, to, x, y, w, h] = numbers?.try_into().ok()?;
            let part = |v: i64| v as f32 / 1e4;
            Some(Spot {
                from: from as f64 / 1e3,
                to: to as f64 / 1e3,
                place: Rect {
                    x: part(x),
                    y: part(y),
                    w: part(w),
                    h: part(h),
                },
            })
        };
        let all = BTreeMap::<String, String>::deserialize(from)?;
        (all.into_iter())
            .map(|(id, text)| {
                let spots: Option<Vec<Spot>> = text.split_terminator(';').map(unpack).collect();
                // What cannot be read would not be covered.
                let spots = spots.ok_or_else(|| {
                    D::Error::custom(format!("the hidden spots of {id} are damaged"))
                })?;
                Ok((id, spots))
            })
            .collect()
    }
}

/// Who to look at in a recording that shows several people or changes its camera, or in one of
/// several cameras of the same talk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Camera {
    /// For one of several cameras: seconds to add to a moment of the talk's sound to get the same
    /// moment of this recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f64>,
    /// In order of time. For one of several cameras: when the person in it speaks. Otherwise whom
    /// to show from one end to the other; none when it is one person all along.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<Turn>,
}

/// A stretch of a recording, in source seconds, and the person who speaks in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Turn {
    pub from: f64,
    pub to: f64,
    /// The middle of their face, in fractions of the picture. Left out where VeeCut cannot tell
    /// who speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Point>,
    /// The recording changes its own camera at `from`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// Where a found file came from and what its licence allows. `veecut fetch` and the documentary
/// recipe fill it in; `veecut sources` lists it; a final render refuses flagged sources that
/// nobody approved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Source {
    /// The page that describes the file (not the raw file address).
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The licence in short form: "public domain", "CC0", "CC BY 4.0", "CC BY-SA 3.0",
    /// "Pexels License", or "unknown".
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_url: Option<String>,
    /// The credit line the licence asks for, ready for the video description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    /// The service it came from: nasa, commons, archive, openverse, pexels, or user.
    #[serde(default)]
    pub provider: String,
    /// The rights are unclear, so a person must check before a final render.
    #[serde(default)]
    pub flag: bool,
    /// Why it is flagged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag_reason: Option<String>,
    /// The user checked the flagged rights and approved the file.
    #[serde(default)]
    pub approved: bool,
    /// Download date, YYYY-MM-DD.
    #[serde(default)]
    pub retrieved: String,
}

impl Source {
    /// Flagged and not yet approved by a person.
    pub fn blocks_final(&self) -> bool {
        self.flag && !self.approved
    }
}

/// Which style was applied, with its variable and slot inputs when supplied.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AppliedStyle {
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: BTreeMap<String, Vec<String>>,
}

/// The installed pack last used for one part of the look. No paths to source folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StyleSource {
    pub id: String,
    /// SHA-256 from `skills check`. A hand-made skill may not be safe to hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

impl StyleSource {
    pub fn name(&self) -> &str {
        self.id.rsplit('/').next().unwrap_or_default()
    }
}

/// One edit.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
pub struct Project {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub kind: VideoKind,
    pub canvas: Canvas,
    #[serde(default)]
    pub look: Look,
    #[serde(default)]
    pub audio: AudioMix,
    #[serde(default)]
    pub captions: CaptionStyle,
    #[serde(default)]
    pub assets: Vec<Asset>,
    /// `tracks[0]` is the main track. Visual tracks draw in order, so later tracks sit on top.
    pub tracks: Vec<Track>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    /// Face boxes over time per asset id (sorted by `t`), found when a recipe ran. Captions use
    /// them to stay off the eyes, mouth and chin. Replace them with `{"op":"set","path":"/faces",...}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub faces: BTreeMap<String, Vec<FaceSample>>,
    /// Who speaks when in the recordings, and how far apart several cameras started, by asset id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cameras: BTreeMap<String, Camera>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<Hidden>,
    /// Provenance and licence of found files, by asset id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, Source>,
    /// Font files, absolute or relative to the project folder, same as asset paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<AppliedStyle>,
    /// Last pack applied per section. Ordinary manual edits leave this history alone.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub style_parts: BTreeMap<String, StyleSource>,
}

impl Serialize for Project {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = 9
            + usize::from(!self.markers.is_empty())
            + usize::from(!self.faces.is_empty())
            + usize::from(!self.cameras.is_empty())
            + usize::from(self.hidden.is_some())
            + usize::from(!self.sources.is_empty())
            + usize::from(!self.fonts.is_empty())
            + usize::from(self.style.is_some())
            + usize::from(!self.style_parts.is_empty());
        let mut state = serializer.serialize_struct("Project", count)?;
        state.serialize_field("version", &self.save_version())?;
        state.serialize_field("name", &self.name)?;
        state.serialize_field("kind", &self.kind)?;
        state.serialize_field("canvas", &self.canvas)?;
        state.serialize_field("look", &self.look)?;
        state.serialize_field("audio", &self.audio)?;
        state.serialize_field("captions", &self.captions)?;
        state.serialize_field("assets", &self.assets)?;
        state.serialize_field("tracks", &self.tracks)?;
        if !self.markers.is_empty() {
            state.serialize_field("markers", &self.markers)?;
        }
        if !self.faces.is_empty() {
            state.serialize_field("faces", &self.faces)?;
        }
        if !self.cameras.is_empty() {
            state.serialize_field("cameras", &self.cameras)?;
        }
        if let Some(hidden) = &self.hidden {
            state.serialize_field("hidden", hidden)?;
        }
        if !self.sources.is_empty() {
            state.serialize_field("sources", &self.sources)?;
        }
        if !self.fonts.is_empty() {
            state.serialize_field("fonts", &self.fonts)?;
        }
        if let Some(style) = &self.style {
            state.serialize_field("style", style)?;
        }
        if !self.style_parts.is_empty() {
            state.serialize_field("style_parts", &self.style_parts)?;
        }
        state.end()
    }
}

/// Whether a loaded project may be saved back; see [`Project::load_checked`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    ReadWrite,
    /// The file has a key this build does not know, written by a newer VeeCut or by hand. Saving
    /// would drop it, so open the project for viewing only. `field` is the JSON pointer of the
    /// first such key, for example `/tracks/1/items/0/glow`.
    ReadOnly {
        field: String,
    },
}

impl Project {
    /// A project with the standard track layout: main, B-roll, text, captions, music, effects.
    pub fn new(name: impl Into<String>, kind: VideoKind, canvas: Canvas) -> Self {
        let track = |id: &str, kind: TrackKind, name: &str| Track {
            id: id.into(),
            kind,
            name: name.into(),
            muted: false,
            hidden: false,
            locked: false,
            items: Vec::new(),
        };
        Project {
            version: LEGACY_PROJECT_VERSION,
            name: name.into(),
            kind,
            canvas,
            look: Look::default(),
            audio: AudioMix::default(),
            captions: CaptionStyle::default(),
            assets: Vec::new(),
            tracks: vec![
                track("main", TrackKind::Main, "Main"),
                track("broll", TrackKind::Overlay, "B-roll"),
                track("text", TrackKind::Text, "Text"),
                track("captions", TrackKind::Captions, "Captions"),
                track("music", TrackKind::Audio, "Music"),
                track("sfx", TrackKind::Audio, "Sound effects"),
            ],
            markers: Vec::new(),
            faces: BTreeMap::new(),
            hidden: None,
            cameras: BTreeMap::new(),
            sources: BTreeMap::new(),
            fonts: Vec::new(),
            style: None,
            style_parts: BTreeMap::new(),
        }
    }

    /// Reads the project in `path`. A file that is not a project, or holds a value
    /// [`Project::validate`] refuses, is an error naming the path and the value's JSON pointer.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading project {}", path.display()))?;
        Self::from_json(path, &text)
    }

    /// Loads like [`Project::load`] and says whether saving the project back would keep every
    /// key in the file that holds something (a key set to null, `[]` or `{}` may go). Older builds
    /// ignore fields they do not know, so without this check a save would silently drop what a
    /// newer VeeCut added.
    pub fn load_checked(path: &Path) -> Result<(Self, Access)> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading project {}", path.display()))?;
        Self::from_json_checked(path, &text)
    }

    /// The normalized project in `text`, the contents of `path` (which errors name).
    pub(crate) fn from_json(path: &Path, text: &str) -> Result<Self> {
        let mut project = Self::parse(path, text)?;
        project.normalize();
        Ok(project)
    }

    /// [`Project::from_json`] and whether this build may save the project back.
    pub(crate) fn from_json_checked(path: &Path, text: &str) -> Result<(Self, Access)> {
        let mut project = Self::parse(path, text)?;
        // Compared before `normalize`, which reorders items, so arrays line up with the file.
        let mut file: serde_json::Value = serde_json::from_str(text)?;
        let access = match unknown_field(&mut file, &serde_json::to_value(&project)?) {
            Some(field) => Access::ReadOnly { field },
            None => Access::ReadWrite,
        };
        project.normalize();
        Ok((project, access))
    }

    /// What saving over `text`, the contents of `path`, would lose: the JSON pointer of the first
    /// key this build does not know. A file from a newer VeeCut is an error with the upgrade
    /// message. `None` also covers a file that is not a project at all, which a save keeps as an
    /// undo step and replaces, as it always has.
    pub(crate) fn dropped_on_save(path: &Path, text: &str) -> Result<Option<String>> {
        if let Some(version) = header_version(text)
            && version > PROJECT_VERSION
        {
            return Err(newer(path, version));
        }
        let Ok(mut file) = serde_json::from_str::<serde_json::Value>(text) else {
            return Ok(None);
        };
        let Ok(project) = Project::deserialize(&file) else {
            return Ok(None);
        };
        if project.version > PROJECT_VERSION {
            return Err(newer(path, project.version));
        }
        Ok(unknown_field(&mut file, &serde_json::to_value(&project)?))
    }

    /// Reads the version before the full parse, so a file from a newer VeeCut gets the upgrade
    /// message rather than an error about a field or variant this build does not have. The
    /// parsed version is checked too, for a file whose header could not be read on its own. Then
    /// the project is validated before `normalize` reorders anything, so the JSON pointer in the
    /// error matches the file.
    fn parse(path: &Path, text: &str) -> Result<Self> {
        if let Some(version) = header_version(text) {
            check_version(path, version)?;
        }
        let project: Project = serde_json::from_str(text).map_err(|error| {
            // A newer VeeCut may add an item type or option without raising the version.
            let hint = if error.to_string().contains("unknown variant") {
                "; if a newer VeeCut saved it, update VeeCut"
            } else {
                ""
            };
            anyhow::Error::new(error).context(format!(
                "{} is not a valid VeeCut project{hint}",
                path.display()
            ))
        })?;
        check_version(path, project.version)?;
        project.validate().map_err(|error| {
            anyhow::anyhow!(
                "{} cannot be opened: {error}. Fix that value in the file.",
                path.display()
            )
        })?;
        Ok(project)
    }

    /// Whether anything here is newer than format 4, so an older VeeCut must refuse the file
    /// instead of dropping it.
    fn needs_v5(&self) -> bool {
        self.canvas.backdrop.is_some()
            || self.look.filter.is_some()
            || !self.cameras.is_empty()
            || self.captions.fixed
            || self.assets.iter().any(|a| a.kind == AssetKind::Lut)
            || self.markers.iter().any(|note| !note.words.is_empty())
            || self.tracks.iter().any(|track| {
                track.locked || track.items.iter().any(|item| item.needs_v5(track.kind))
            })
    }

    pub(crate) fn save_version(&self) -> u32 {
        if self.hidden.is_some() {
            return PROJECT_VERSION;
        }
        if self.needs_v5() {
            return EDITOR_PROJECT_VERSION;
        }
        if !self.style_parts.is_empty() {
            return STYLE_SOURCES_VERSION;
        }
        if self
            .markers
            .iter()
            .any(|m| m.region.is_some() || !m.items.is_empty())
        {
            return ANCHORED_NOTES_VERSION;
        }
        if self.style.is_some()
            || self
                .tracks
                .iter()
                .flat_map(|track| &track.items)
                .any(|item| {
                    item.has_compositing()
                        || match &item.body {
                            ItemBody::Shape(_) | ItemBody::Adjust(_) => true,
                            ItemBody::Text(text) => {
                                text.preset == TextPreset::Plain
                                    || text.style.tracking.is_some()
                                    || text.style.weight.is_some()
                            }
                            _ => false,
                        }
                })
        {
            COMPOSITING_PROJECT_VERSION
        } else {
            LEGACY_PROJECT_VERSION
        }
    }

    /// Writes pretty JSON atomically (see [`crate::fsutil::write_atomic`]) so a crash never
    /// leaves half a file.
    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        crate::fsutil::write_atomic(path, self.to_json()?.as_bytes())
    }

    /// The exact text [`Project::save`] writes: pretty JSON and a final newline.
    pub(crate) fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)? + "\n")
    }

    /// End of the last item on any track. Captions go with what people see and hear, so a page that
    /// runs past all of that does not make the video longer.
    pub fn duration(&self) -> f64 {
        let end = |captions: bool| {
            let tracks = self.tracks.iter().filter(|t| t.id != SCENERY);
            tracks
                .filter(|t| (t.kind == TrackKind::Captions) == captions)
                .flat_map(|t| t.items.iter())
                .map(Item::end)
                .fold(0.0, f64::max)
        };
        match end(false) {
            0.0 => end(true),
            end => end,
        }
    }

    /// Where the picture ends. A voice without one yet is as long as it lasts.
    pub fn picture_end(&self) -> f64 {
        let picture = self.main().items.last().map(Item::end);
        picture.unwrap_or_else(|| self.duration())
    }

    pub fn main(&self) -> &Track {
        &self.tracks[0]
    }

    pub fn main_mut(&mut self) -> &mut Track {
        &mut self.tracks[0]
    }

    pub fn track(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_index(&self, id: &str) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == id)
    }

    /// First track of a kind, by name when several exist (for example the "sfx" audio track).
    pub fn track_of_kind(&self, kind: TrackKind) -> Option<usize> {
        self.tracks.iter().position(|t| t.kind == kind)
    }

    /// (track index, item index) of an item id.
    pub fn find(&self, item_id: &str) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(ti, t)| {
            t.items
                .iter()
                .position(|i| i.id == item_id)
                .map(|ii| (ti, ii))
        })
    }

    pub fn item(&self, item_id: &str) -> Option<&Item> {
        self.find(item_id).map(|(t, i)| &self.tracks[t].items[i])
    }

    pub fn item_mut(&mut self, item_id: &str) -> Option<&mut Item> {
        self.find(item_id)
            .map(move |(t, i)| &mut self.tracks[t].items[i])
    }

    pub fn asset(&self, id: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.id == id)
    }

    /// Absolute path of an asset for a project stored in `project_dir`.
    pub fn asset_path(&self, project_dir: &Path, asset: &Asset) -> PathBuf {
        if asset.path.is_absolute() {
            asset.path.clone()
        } else {
            project_dir.join(&asset.path)
        }
    }

    /// A new id like `clip-7` that no asset, track or item uses yet.
    pub fn new_id(&self, prefix: &str) -> String {
        let taken = |id: &str| {
            self.assets.iter().any(|a| a.id == id)
                || self
                    .tracks
                    .iter()
                    .any(|t| t.id == id || t.items.iter().any(|i| i.id == id))
        };
        let mut n = 1 + self
            .tracks
            .iter()
            .flat_map(|t| t.items.iter().map(|i| i.id.as_str()).chain([t.id.as_str()]))
            .chain(self.assets.iter().map(|a| a.id.as_str()))
            .filter_map(|id| {
                id.strip_prefix(prefix)?
                    .strip_prefix('-')?
                    .parse::<u64>()
                    .ok()
            })
            .max()
            .unwrap_or(0);
        loop {
            let id = format!("{prefix}-{n}");
            if !taken(&id) {
                return id;
            }
            n += 1;
        }
    }

    /// Main-track clip covering timeline time `t`: (item index, item).
    pub fn main_at(&self, t: f64) -> Option<(usize, &Item)> {
        let items = &self.main().items;
        // With crossfades two clips overlap; the later one wins once it has started.
        items.iter().enumerate().rev().find(|(_, i)| i.contains(t))
    }

    /// Maps a time in a source file to the timeline through the main track, if that moment was
    /// kept. Used to place captions and markers recorded against the raw footage.
    pub fn source_to_timeline(&self, asset_id: &str, src_t: f64) -> Option<f64> {
        let items = &self.main().items;
        items.iter().enumerate().find_map(|(i, item)| {
            let clip = item.clip()?;
            if clip.asset != asset_id {
                return None;
            }
            // In a crossfade the later clip counts.
            let end = items.get(i + 1).map_or(f64::INFINITY, |next| next.start);
            let src_out = clip.src_out(item.end().min(end) - item.start);
            (src_t >= clip.src_in && src_t < src_out)
                .then(|| item.start + (src_t - clip.src_in) / clip.speed)
        })
    }

    /// Re-establishes the invariants after an edit: main track back to back (crossfades
    /// overlap), other tracks sorted by start, no negative starts or durations, zooms sorted.
    pub fn normalize(&mut self) {
        let mut t = 0.0;
        let mut prev_duration = f64::INFINITY;
        for item in self
            .tracks
            .first_mut()
            .into_iter()
            .flat_map(|track| &mut track.items)
        {
            let overlap = item
                .clip()
                .map(|c| {
                    c.overlap()
                        .min(prev_duration / 2.0)
                        .min(item.duration / 2.0)
                })
                .unwrap_or(0.0);
            item.start = (t - overlap).max(0.0);
            t = item.start + item.duration;
            prev_duration = item.duration;
        }
        for track in &mut self.tracks {
            for item in &mut track.items {
                item.start = item.start.max(0.0);
                item.duration = item.duration.max(0.0);
                if let ItemBody::Clip(c) = &mut item.body {
                    c.zooms.sort_by(|a, b| a.at.total_cmp(&b.at));
                }
            }
            if track.kind != TrackKind::Main {
                track.items.sort_by(|a, b| a.start.total_cmp(&b.start));
            }
        }
        self.markers.sort_by(|a, b| a.at.total_cmp(&b.at));
    }

    /// Checks everything an edit can break and every value no render can use, and explains the
    /// first problem in plain words after the JSON pointer of the bad value, for example
    /// `at /tracks/0/items/2/speed: ...`. Main-track starts are not checked: `normalize` computes
    /// them from the durations, so a project passes or fails the same before and after it is
    /// normalized, and the pointers of a file checked before normalizing match the file.
    pub fn validate(&self) -> Result<()> {
        if !(LEGACY_PROJECT_VERSION..=PROJECT_VERSION).contains(&self.version) {
            bail!(
                "at /version: project version {} is not supported",
                self.version
            );
        }
        for (section, source) in &self.style_parts {
            if !crate::look::SECTION_NAMES.contains(&section.as_str()) {
                bail!("at /style_parts: unknown section {section:?}");
            }
            if source.id.chars().any(char::is_control)
                || !source.id.contains('/')
                || source
                    .id
                    .split('/')
                    .any(|part| matches!(part, "" | "." | "..") || part.contains('\\'))
            {
                bail!("at /style_parts/{section}/id: expected a skill registry ID");
            }
            if source.digest.as_ref().is_some_and(|digest| {
                digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit())
            }) {
                bail!("at /style_parts/{section}/digest: expected a SHA-256 digest");
            }
        }
        for (side, pixels) in [("width", self.canvas.width), ("height", self.canvas.height)] {
            if !(16..=MAX_CANVAS_SIDE).contains(&pixels) || pixels % 2 == 1 {
                bail!(
                    "at /canvas/{side}: canvas {side} {pixels} must be an even number of pixels from 16 to {MAX_CANVAS_SIDE}"
                );
            }
        }
        if !(1.0..=120.0).contains(&self.canvas.fps) {
            bail!(
                "at /canvas/fps: canvas fps {} must be between 1 and 120",
                self.canvas.fps
            );
        }
        // ffmpeg's loudnorm refuses targets outside these, so every render with sound would fail.
        if !(-70.0..=-5.0).contains(&self.audio.target_lufs) {
            bail!(
                "at /audio/target_lufs: loudness target {} LUFS must be from -70 to -5",
                self.audio.target_lufs
            );
        }
        if !(-9.0..=0.0).contains(&self.audio.true_peak_db) {
            bail!(
                "at /audio/true_peak_db: true peak {} dBTP must be from -9 to 0",
                self.audio.true_peak_db
            );
        }
        if self.tracks.first().map(|t| t.kind) != Some(TrackKind::Main) {
            let at = if self.tracks.is_empty() {
                "/tracks"
            } else {
                "/tracks/0/kind"
            };
            bail!("at {at}: the first track must be the main track");
        }
        if let Some(ti) = (1..self.tracks.len()).find(|&ti| self.tracks[ti].kind == TrackKind::Main)
        {
            bail!("at /tracks/{ti}/kind: a project has exactly one main track");
        }
        let mut ids = std::collections::HashSet::new();
        for (n, a) in self.assets.iter().enumerate() {
            if !ids.insert(a.id.as_str()) {
                bail!("at /assets/{n}/id: id {:?} is used twice", a.id);
            }
            // Files are named after it, such as `transcript-asset-2.json`.
            if a.id.contains(['/', '\\', ':']) {
                bail!(
                    "at /assets/{n}/id: id {:?} must not have / \\ or : in it",
                    a.id
                );
            }
        }
        if let Some(id) = self.sources.keys().find(|id| self.asset(id).is_none()) {
            let mut at = String::from("/sources/");
            escape_into(&mut at, id);
            bail!("at {at}: sources lists {id:?}, which is not an asset of this project");
        }
        match &self.canvas.backdrop {
            Some(Backdrop::Blur { amount }) => {
                let at = "/canvas/backdrop/blur";
                in_range(at, "the backdrop", "amount", *amount, 0.0..=1.0)?;
            }
            Some(Backdrop::Image { asset }) => {
                let at = "/canvas/backdrop/image/asset";
                match self.asset(asset) {
                    Some(a) if a.kind == AssetKind::Image => {}
                    Some(_) => bail!("at {at}: backdrop asset {asset:?} is not a picture"),
                    None => bail!("at {at}: backdrop asset {asset:?} is not in the project"),
                }
            }
            Some(Backdrop::Gradient { angle, .. }) if !angle.is_finite() => {
                bail!("at /canvas/backdrop/gradient/angle: gradient angle must be finite");
            }
            Some(Backdrop::Gradient { .. }) | None => {}
        }
        if let Some(filter) = &self.look.filter {
            self.validate_filter("/look/filter", "the project look", filter)?;
        }
        // The main track plays back to back from 0, so its durations add up to where it ends.
        let mut main_end = 0.0;
        for (ti, track) in self.tracks.iter().enumerate() {
            if !ids.insert(track.id.as_str()) {
                bail!("at /tracks/{ti}/id: id {:?} is used twice", track.id);
            }
            for (ii, item) in track.items.iter().enumerate() {
                let (at, id) = (format!("/tracks/{ti}/items/{ii}"), &item.id);
                if !ids.insert(id.as_str()) {
                    bail!("at {at}/id: id {id:?} is used twice");
                }
                if !item.duration.is_finite() || item.duration <= 0.0 {
                    bail!(
                        "at {at}/duration: item {id} has duration {}; it must be a finite number of seconds above 0",
                        shown(item.duration)
                    );
                }
                let end = if ti == 0 {
                    main_end += item.duration;
                    main_end
                } else if (0.0..=MAX_TIMELINE).contains(&item.start) {
                    item.end()
                } else {
                    bail!(
                        "at {at}/start: item {id} starts at {}s; a start must be from 0 to 24 hours ({MAX_TIMELINE}s)",
                        shown(item.start)
                    );
                };
                if end > MAX_TIMELINE {
                    bail!(
                        "at {at}/duration: item {id} ends {}s in, past the 24 hours ({MAX_TIMELINE}s) a timeline can hold",
                        shown(end)
                    );
                }
                item.validate_compositing(track.kind, &at)?;
                self.validate_body(track, item, &at)?;
            }
        }
        // A marker may sit before 0: recipes and the editor pin review notes at -1, off the
        // timeline.
        for (n, marker) in self.markers.iter().enumerate() {
            let at = format!("/markers/{n}");
            if !marker.at.is_finite() {
                bail!("at {at}/at: a marker needs a finite time");
            }
            if let Some(r) = marker.region
                && (!(0.0..=1.0).contains(&r.x)
                    || !(0.0..=1.0).contains(&r.y)
                    || !(r.w > 0.0 && r.h > 0.0 && r.x + r.w <= 1.0 && r.y + r.h <= 1.0))
            {
                bail!(
                    "at {at}/region: a marker region must fit inside the canvas and have a positive size"
                );
            }
            let mut unique = std::collections::HashSet::new();
            if marker
                .items
                .iter()
                .any(|id| id.trim().is_empty() || !unique.insert(id))
            {
                bail!("at {at}/items: marker target ids must be nonempty and unique");
            }
            if marker.words.iter().any(|word| !word.at.is_finite()) {
                bail!("at {at}/words: a word needs a finite time");
            }
        }
        Ok(())
    }

    /// Checks an item's own fields; `at` is the item's JSON pointer, which every error starts with.
    fn validate_body(&self, track: &Track, item: &Item, at: &str) -> Result<()> {
        let id = &item.id;
        match (&item.body, track.kind) {
            (ItemBody::Clip(c), TrackKind::Main | TrackKind::Overlay | TrackKind::Audio) => {
                let Some(asset) = self.asset(&c.asset) else {
                    bail!(
                        "at {at}/asset: clip {id} uses asset {:?}, which the project does not have",
                        c.asset
                    );
                };
                if track.kind == TrackKind::Audio && asset.kind == AssetKind::Image {
                    bail!("at {at}/asset: clip {id}: an image cannot go on an audio track");
                }
                if asset.kind == AssetKind::Lut {
                    bail!(
                        "at {at}/asset: clip {id}: {:?} is a color file for filters and cannot play on a track",
                        c.asset
                    );
                }
                check_speed(at, id, c.speed)?;
                if !(c.volume >= 0.0 && c.volume.is_finite()) {
                    bail!(
                        "at {at}/volume: clip {id}: volume {} must be 0 (silent) or more",
                        c.volume
                    );
                }
                if !(c.src_in >= 0.0 && c.src_in.is_finite()) {
                    bail!("at {at}/src_in: clip {id}: src_in cannot be negative");
                }
                for (field, fade) in [("fade_in", c.fade_in), ("fade_out", c.fade_out)] {
                    if !(fade >= 0.0 && fade.is_finite()) {
                        bail!(
                            "at {at}/{field}: clip {id}: {field} {} must be 0 or more seconds",
                            shown(fade)
                        );
                    }
                }
                if asset.kind != AssetKind::Image && asset.duration > 0.0 {
                    let over = c.src_out(item.duration) - asset.duration;
                    // One frame of slack: probed durations and frame rounding disagree slightly.
                    if over > 1.0 / self.canvas.fps + 1e-6 {
                        bail!(
                            "at {at}: clip {id} runs {}s past the end of {} ({:.3}s long)",
                            shown((over * 1000.0).round() / 1000.0),
                            asset.id,
                            asset.duration
                        );
                    }
                }
                if let Some(kb) = &c.ken_burns {
                    if !(0.0..=1.0).contains(&kb.phase[0])
                        || !(kb.phase[0]..=1.0).contains(&kb.phase[1])
                    {
                        bail!(
                            "at {at}/ken_burns/phase: clip {id}: Ken Burns phase must satisfy 0 <= start <= end <= 1"
                        );
                    }
                    if ![kb.from_scale, kb.to_scale]
                        .iter()
                        .all(|s| s.is_finite() && *s > 0.0)
                    {
                        bail!(
                            "at {at}/ken_burns: clip {id}: Ken Burns scales must be finite and positive"
                        );
                    }
                    if ![kb.from_focus, kb.to_focus]
                        .into_iter()
                        .flatten()
                        .all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y))
                    {
                        bail!(
                            "at {at}/ken_burns: clip {id}: Ken Burns focus coordinates must be between 0 and 1"
                        );
                    }
                }
                for (n, z) in c.zooms.iter().enumerate() {
                    // A negative `at` keeps the phase of a zoom that began before this clip,
                    // for example on a cut-out copied from part of a main-track clip.
                    if !(z.scale >= 1.0 && z.scale <= 4.0)
                        || !(z.duration > 0.0 && z.duration.is_finite())
                        || !z.at.is_finite()
                    {
                        bail!(
                            "at {at}/zooms/{n}: clip {id}: zoom at {}s needs scale 1..4 and a positive duration",
                            shown(z.at)
                        );
                    }
                }
                if let Some(f) = c.frame
                    && (f.w <= 0.0 || f.h <= 0.0)
                {
                    bail!("at {at}/frame: clip {id}: frame needs a positive width and height");
                }
                if let Some(tr) = &c.transition
                    && !(tr.duration.is_finite() && tr.duration >= 0.0)
                {
                    bail!(
                        "at {at}/transition/duration: clip {id}: transition duration must be 0 or more seconds"
                    );
                }
                if let Some(g) = &c.grade {
                    if !(0.0..=1.0).contains(&g.halftone)
                        || !(0.0..=1.0).contains(&g.vignette)
                        || !(0.0..=1.0).contains(&g.pixelate)
                    {
                        bail!(
                            "at {at}/grade: clip {id}: grade halftone, vignette and pixelate must be between 0 and 1"
                        );
                    }
                    if let Some(r) = g.recolor
                        && ![r.from, r.to, r.target]
                            .iter()
                            .all(|d| (0.0..=360.0).contains(d))
                    {
                        bail!(
                            "at {at}/grade/recolor: clip {id}: recolor hues must be degrees between 0 and 360"
                        );
                    }
                }
                if let Some(m) = &c.mask {
                    if track.kind == TrackKind::Audio {
                        bail!("at {at}/mask: clip {id}: a mask only works on picture tracks");
                    }
                    match self.asset(&m.asset) {
                        Some(a) if matches!(a.kind, AssetKind::Video | AssetKind::Image) => {}
                        Some(_) => bail!(
                            "at {at}/mask/asset: clip {id}: mask asset {:?} has no picture",
                            m.asset
                        ),
                        None => bail!(
                            "at {at}/mask/asset: clip {id}: mask asset {:?} is not in the project",
                            m.asset
                        ),
                    }
                    if !(m.offset.is_finite() && m.offset >= 0.0)
                        || !(0.0..=0.05).contains(&m.outline)
                    {
                        bail!(
                            "at {at}/mask: clip {id}: mask offset must be 0 or more and outline between 0 and 0.05"
                        );
                    }
                    in_range(at, &format!("clip {id}"), "mask/blur", m.blur, 0.0..=1.0)?;
                }
                if c.needs_v5() {
                    self.validate_clip_v5(track.kind, c, id, at)?;
                }
                Ok(())
            }
            (ItemBody::Text(t), TrackKind::Text | TrackKind::Overlay) => {
                if t.text.trim().is_empty() {
                    bail!("at {at}/text: text {id} is empty");
                }
                if t.style
                    .tracking
                    .is_some_and(|tracking| !tracking.is_finite())
                {
                    bail!("at {at}/style/tracking: text {id}: tracking must be finite");
                }
                if t.style
                    .weight
                    .is_some_and(|weight| !(1..=1000).contains(&weight))
                {
                    bail!(
                        "at {at}/style/weight: text {id}: font weight must be between 1 and 1000"
                    );
                }
                if let Some(seconds) = t.anim_secs {
                    let owner = format!("text {id}");
                    in_range(at, &owner, "anim_secs", seconds as f32, 0.1..=3.0)?;
                }
                Ok(())
            }
            (ItemBody::Shape(shape), TrackKind::Overlay) => {
                validate_frame(at, id, shape.frame)?;
                if !shape.radius.is_finite() || shape.radius < 0.0 {
                    bail!("at {at}/radius: shape {id}: radius must be finite and nonnegative");
                }
                if let Some(stroke) = shape.stroke
                    && (!stroke.width.is_finite() || stroke.width < 0.0)
                {
                    bail!(
                        "at {at}/stroke/width: shape {id}: stroke width must be finite and nonnegative"
                    );
                }
                if let Some(Fill::Gradient { angle, .. }) = shape.fill
                    && !angle.is_finite()
                {
                    bail!("at {at}/fill/gradient/angle: shape {id}: gradient angle must be finite");
                }
                shape
                    .anim
                    .map_or(Ok(()), |anim| anim.validate(at, &format!("shape {id}")))
            }
            (ItemBody::Adjust(adjust), TrackKind::Overlay) => validate_frame(at, id, adjust.frame),
            (ItemBody::Caption(c), TrackKind::Captions) => {
                if c.words.is_empty() {
                    bail!("at {at}/words: caption {id} has no words");
                }
                Ok(())
            }
            (_, kind) => bail!("at {at}: item {id} cannot go on a {kind:?} track"),
        }
    }

    /// Checks the fields format 5 added to a clip.
    fn validate_clip_v5(&self, track: TrackKind, c: &Clip, id: &str, at: &str) -> Result<()> {
        let clip = format!("clip {id}");
        let check = |field: &str, value: f32, range| in_range(at, &clip, field, value, range);
        check("turn", f32::from(c.turn), 0.0..=3.0)?;
        if let Some(r) = c.crop {
            // The slack is for sums such as 0.35 + 0.65, which f32 can round past 1.
            let inside =
                |from: f32, size: f32| from >= 0.0 && size >= 0.05 && from + size <= 1.0001;
            if !(inside(r.x, r.w) && inside(r.y, r.h)) {
                bail!(
                    "at {at}/crop: {clip}: crop must stay inside the source picture and be at least 0.05 wide and high"
                );
            }
        }
        if let Some(t) = &c.tune {
            for (field, value) in [
                ("tune/brightness", t.brightness),
                ("tune/contrast", t.contrast),
                ("tune/saturation", t.saturation),
                ("tune/temperature", t.temperature),
                ("tune/tint", t.tint),
                ("tune/highlights", t.highlights),
                ("tune/shadows", t.shadows),
            ] {
                check(field, value, -1.0..=1.0)?;
            }
            check("tune/sharpen", t.sharpen, 0.0..=1.0)?;
            check("tune/fade", t.fade, 0.0..=1.0)?;
        }
        if let Some(filter) = &c.filter {
            self.validate_filter(&format!("{at}/filter"), &clip, filter)?;
        }
        if let Some(s) = &c.shape {
            check("shape/center/x", s.center.x, 0.0..=1.0)?;
            check("shape/center/y", s.center.y, 0.0..=1.0)?;
            check("shape/width", s.width, 0.01..=2.0)?;
            check("shape/height", s.height, 0.01..=2.0)?;
            check("shape/feather", s.feather, 0.0..=1.0)?;
            if !s.rotate.is_finite() {
                bail!("at {at}/shape/rotate: {clip}: rotate must be finite");
            }
        }
        if let Some(k) = &c.key {
            check("key/similarity", k.similarity, 0.0..=1.0)?;
            check("key/smooth", k.smooth, 0.0..=1.0)?;
            check("key/spill", k.spill, 0.0..=1.0)?;
        }
        if c.heard && track != TrackKind::Overlay {
            bail!(
                "at {at}/heard: {clip}: heard is for overlay clips; on this track a clip always plays its sound unless it is muted"
            );
        }
        if let Some(clean) = c.clean {
            check("clean", clean, 0.0..=1.0)?;
        }
        if let Some(anim) = &c.anim {
            anim.validate(at, &clip)?;
        }
        Ok(())
    }

    /// Checks a filter at the JSON pointer `at`; `owner` says whose it is.
    fn validate_filter(&self, at: &str, owner: &str, filter: &Filter) -> Result<()> {
        in_range(at, owner, "amount", filter.amount, 0.0..=1.0)?;
        let Some(lut) = filter.lut() else {
            return Ok(());
        };
        let at = format!("{at}/look/lut/asset");
        match self.asset(lut) {
            Some(a) if a.kind == AssetKind::Lut => Ok(()),
            Some(_) => bail!("at {at}: {owner}: filter asset {lut:?} is not a .cube color file"),
            None => bail!("at {at}: {owner}: filter asset {lut:?} is not in the project"),
        }
    }
}

/// Refuses a clip speed no render can use; `at` is the clip's JSON pointer.
pub(crate) fn check_speed(at: &str, id: &str, speed: f64) -> Result<()> {
    if !SPEEDS.contains(&speed) {
        bail!(
            "at {at}/speed: clip {id}: speed {} must be from {} to {}",
            shown(speed),
            SPEEDS.start(),
            SPEEDS.end()
        );
    }
    Ok(())
}

/// Refuses `value`, the number at `field` under the JSON pointer `at`, outside `range`.
fn in_range(
    at: &str,
    owner: &str,
    field: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
) -> Result<()> {
    if !range.contains(&value) {
        // Written as f32: as f64 a typed 0.3 would read 0.30000001192092896.
        let value = if value.abs() < 1e9 {
            value.to_string()
        } else {
            format!("{value:e}")
        };
        let (from, to) = range.into_inner();
        bail!(
            "at {at}/{field}: {owner}: {} {value} must be from {from} to {to}",
            field.rsplit('/').next().unwrap_or(field)
        );
    }
    Ok(())
}

fn validate_frame(at: &str, id: &str, frame: Option<Rect>) -> Result<()> {
    if let Some(f) = frame
        && (![f.x, f.y, f.w, f.h].into_iter().all(f32::is_finite) || f.w <= 0.0 || f.h <= 0.0)
    {
        bail!(
            "at {at}/frame: item {id}: frame must be finite and have a positive width and height"
        );
    }
    Ok(())
}

/// Seconds or another number in an error: as written up to a billion, in e-notation past it, so
/// a hand-typed 1e300 stays short.
fn shown(value: f64) -> String {
    if value.abs() < 1e9 {
        value.to_string()
    } else {
        format!("{value:e}")
    }
}

/// The `version` field read on its own, so a newer project's other changes cannot hide it.
fn header_version(text: &str) -> Option<u32> {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    serde_json::from_str::<Header>(text)
        .ok()
        .map(|header| header.version)
}

fn check_version(path: &Path, version: u32) -> Result<()> {
    if version > PROJECT_VERSION {
        return Err(newer(path, version));
    }
    if version < LEGACY_PROJECT_VERSION {
        bail!(
            "{} has an unsupported project version {version}",
            path.display()
        );
    }
    Ok(())
}

/// The error for a project from a newer VeeCut, the same from loading and from saving.
fn newer(path: &Path, version: u32) -> anyhow::Error {
    anyhow::anyhow!(
        "{} was saved by a newer VeeCut (project version {version}); update VeeCut",
        path.display()
    )
}

/// The JSON pointer of the first key in `file` that saving would drop and that this build does
/// not know; `saved` is the project parsed from `file`, serialized again.
///
/// A key missing from `saved` is either unknown or a known field the serializer leaves out at its
/// default (`"markers": []`, `"blend": "normal"`). One whose value is null, `[]` or `{}` holds
/// nothing to lose. For any other, the project is parsed again with that key's value replaced by
/// a string, then by an object under a key no type has: every known field rejects one of the two,
/// so a key that takes both is one this build ignores. The blind spot is a known field that
/// accepts free-form JSON; the project has none. Keys at the same place in the schema are tried
/// once. A key repeated within one object of a hand-merged file has already collapsed to its last
/// value when this runs; that case is out of scope.
fn unknown_field(file: &mut serde_json::Value, saved: &serde_json::Value) -> Option<String> {
    let mut missing = Vec::new();
    missing_keys(
        file,
        saved,
        &mut String::new(),
        &mut String::new(),
        &mut missing,
    );
    let mut known = std::collections::HashSet::new();
    for (pointer, place) in missing {
        if known.contains(&place) {
            continue;
        }
        if ignored(file, &pointer) {
            return Some(pointer);
        }
        known.insert(place);
    }
    None
}

/// Collects the pointer and schema place of every key in `file` that `saved` lacks, except keys
/// whose value is empty. A place is the pointer with array positions written `~*` and each
/// object's `type` tag added as `~t<tag>`. In an escaped key `~` is always followed by 0 or 1, so
/// places cannot collide, and keys with the same place belong to the same field of one Rust type.
fn missing_keys(
    file: &serde_json::Value,
    saved: &serde_json::Value,
    pointer: &mut String,
    place: &mut String,
    out: &mut Vec<(String, String)>,
) {
    use serde_json::Value;
    use std::fmt::Write as _;
    match file {
        Value::Object(map) => {
            let (pointer_len, place_len) = (pointer.len(), place.len());
            if let Some(Value::String(tag)) = map.get("type") {
                place.push_str("~t");
                escape_into(place, tag);
            }
            let tagged_len = place.len();
            for (key, value) in map {
                pointer.push('/');
                escape_into(pointer, key);
                place.push('/');
                escape_into(place, key);
                match saved.get(key) {
                    Some(kept) => missing_keys(value, kept, pointer, place, out),
                    None if holds_nothing(value) => {}
                    None => out.push((pointer.clone(), place.clone())),
                }
                pointer.truncate(pointer_len);
                place.truncate(tagged_len);
            }
            place.truncate(place_len);
        }
        // Derived deserializers keep every element, so the arrays line up by position.
        Value::Array(list) => {
            let Some(kept) = saved.as_array() else {
                return;
            };
            let (pointer_len, place_len) = (pointer.len(), place.len());
            place.push_str("/~*");
            for (i, (value, kept)) in list.iter().zip(kept).enumerate() {
                let _ = write!(pointer, "/{i}");
                missing_keys(value, kept, pointer, place, out);
                pointer.truncate(pointer_len);
            }
            place.truncate(place_len);
        }
        _ => {}
    }
}

/// Null, `[]` or `{}`: a key with such a value holds nothing a save could lose.
fn holds_nothing(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::Array(list) => list.is_empty(),
        serde_json::Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// Appends `key` escaped for a JSON pointer: `~` as `~0` and `/` as `~1`.
fn escape_into(out: &mut String, key: &str) {
    for c in key.chars() {
        match c {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            c => out.push(c),
        }
    }
}

/// Whether this build ignores the key at `pointer`: the project still parses with the key's
/// value replaced by a string, and again by an object under a key no type has.
fn ignored(file: &mut serde_json::Value, pointer: &str) -> bool {
    let Some(original) = file.pointer_mut(pointer).map(std::mem::take) else {
        return false;
    };
    let probes = [
        serde_json::json!("\u{1}veecut probe"),
        serde_json::json!({ "\u{1}veecut probe": { "\u{1}veecut probe": [] } }),
    ];
    let accepted = probes.into_iter().all(|probe| {
        if let Some(slot) = file.pointer_mut(pointer) {
            *slot = probe;
        }
        Project::deserialize(&*file).is_ok()
    });
    if let Some(slot) = file.pointer_mut(pointer) {
        *slot = original;
    }
    accepted
}

impl Item {
    /// Checks motion, effects and blend; `at` is the item's JSON pointer, which every error
    /// starts with.
    fn validate_compositing(&self, track: TrackKind, at: &str) -> Result<()> {
        let id = &self.id;
        if (track == TrackKind::Audio || matches!(self.body, ItemBody::Caption(_)))
            && self.has_compositing()
        {
            bail!("at {at}: item {id}: captions and audio cannot use motion, effects or blend");
        }
        if self
            .group
            .as_ref()
            .is_some_and(|name| name.trim().is_empty())
        {
            bail!("at {at}/group: item {id}: a group needs a name; leave it out for no group");
        }
        // Only fields the compositor draws are accepted: Overlay items take all three, Main-track
        // clips motion and effects, Text-track items motion.
        if track == TrackKind::Main && self.blend != Blend::Normal {
            bail!(
                "at {at}/blend: item {id}: main-track clips draw with the normal blend only; put the layer on an overlay track"
            );
        }
        if track == TrackKind::Text && (!self.effects.is_empty() || self.blend != Blend::Normal) {
            bail!(
                "at {at}: item {id}: text-track items can use motion only; put effects and blend on an overlay track"
            );
        }
        let mega = matches!(&self.body, ItemBody::Text(text) if text.preset == TextPreset::Mega);
        if (mega || matches!(self.body, ItemBody::Adjust(_))) && self.blend != Blend::Normal {
            bail!(
                "at {at}/blend: item {id}: adjustment layers and Mega text draw with the normal blend only"
            );
        }
        if mega && !self.effects.is_empty() {
            bail!("at {at}/effects: item {id}: Mega text can use motion only");
        }
        if let Some(motion) = &self.motion {
            if motion.keys.len() > MAX_MOTION_KEYS {
                bail!(
                    "at {at}/motion/keys: item {id}: motion can have at most {MAX_MOTION_KEYS} keys"
                );
            }
            if !motion.origin.x.is_finite() || !motion.origin.y.is_finite() {
                bail!("at {at}/motion/origin: item {id}: motion pivot must be finite");
            }
            let mut previous = f64::NEG_INFINITY;
            for (n, key) in motion.keys.iter().enumerate() {
                let at = format!("{at}/motion/keys/{n}");
                let t = key.time(self.duration);
                if !t.is_finite() || t <= previous {
                    bail!(
                        "at {at}/t: item {id}: motion key times must be finite and strictly increasing"
                    );
                }
                if ![key.x, key.y, key.rotate].into_iter().all(f32::is_finite) {
                    bail!("at {at}: item {id}: motion position and rotation must be finite");
                }
                if ![key.scale, key.scale_x]
                    .into_iter()
                    .all(|s| s.is_finite() && s > 0.0)
                {
                    bail!("at {at}: item {id}: motion scales must be finite and positive");
                }
                if ![key.opacity, key.reveal]
                    .into_iter()
                    .all(|a| (0.0..=1.0).contains(&a))
                {
                    bail!("at {at}: item {id}: motion opacity and reveal must be between 0 and 1");
                }
                previous = t;
            }
        }
        if self.effects.len() > 8 {
            bail!("at {at}/effects: item {id}: at most 8 effects are allowed");
        }
        if let Some(n) = self.effects.iter().position(|fx| {
            ![fx.amount, fx.size, fx.speed]
                .into_iter()
                .all(f32::is_finite)
        }) {
            bail!("at {at}/effects/{n}: item {id}: effect controls must be finite");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_version_follows_used_fields_and_legacy_bytes_stay_identical() {
        // Synthetic v1 file in the original writer's field order and formatting.
        const LEGACY: &str = r##"{
  "version": 1,
  "name": "legacy",
  "kind": "explainer",
  "canvas": {
    "width": 1920,
    "height": 1080,
    "fps": 30.0,
    "background": "#000000"
  },
  "look": {
    "preset": "natural",
    "brightness": 0.0,
    "contrast": 0.0,
    "saturation": 0.0,
    "temperature": 0.0,
    "vignette": 0.0
  },
  "audio": {
    "target_lufs": -14.0,
    "true_peak_db": -1.0,
    "duck_db": 12.0,
    "voice_cleanup": true
  },
  "captions": {
    "mode": "highlight",
    "font": "Montserrat",
    "size": 0.045,
    "color": "#FFFFFF",
    "highlight": "#FFD400",
    "stroke": 0.12,
    "shadow": true,
    "boxed": false,
    "ink_on_light": false,
    "uppercase": true,
    "position": 0.7,
    "max_words": 3,
    "max_chars": 20
  },
  "assets": [],
  "tracks": [
    {
      "id": "main",
      "kind": "main",
      "name": "Main",
      "muted": false,
      "hidden": false,
      "items": []
    },
    {
      "id": "broll",
      "kind": "overlay",
      "name": "B-roll",
      "muted": false,
      "hidden": false,
      "items": [
        {
          "id": "card",
          "start": 0.0,
          "duration": 2.0,
          "type": "text",
          "text": "Hello",
          "preset": "card",
          "anim_in": "fade",
          "anim_out": "fade"
        }
      ]
    }
  ]
}
"##;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROJECT_FILE);
        std::fs::write(&path, LEGACY).unwrap();
        let mut project = Project::load(&path).unwrap();
        assert_eq!(project.version, 1);
        project.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), LEGACY);

        let upgraded = project.item_mut("card").unwrap();
        let ItemBody::Text(text) = &mut upgraded.body else {
            unreachable!("fixture contains a text item");
        };
        text.style.tracking = Some(-0.035);
        project.save(&path).unwrap();
        assert_eq!(
            Project::load(&path).unwrap().version,
            COMPOSITING_PROJECT_VERSION
        );
        project.tracks[1].items[0].motion = Some(Motion::default());
        project.save(&path).unwrap();
        project = Project::load(&path).unwrap();
        assert!(project.item("card").unwrap().motion.is_some());

        let text = &mut project.tracks[1].items[0];
        text.motion = None;
        if let ItemBody::Text(body) = &mut text.body {
            body.style.tracking = None;
        }
        project.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), LEGACY);
    }

    #[test]
    fn legacy_looks_stay_unattributed_and_only_recorded_parts_require_v4() {
        let mut p = Project::new("old look", VideoKind::Explainer, Canvas::square());
        p.style = Some(AppliedStyle {
            name: "classic".into(),
            ..Default::default()
        });
        let path = Path::new(PROJECT_FILE);
        let legacy = p.to_json().unwrap();
        let (mut p, access) = Project::from_json_checked(path, &legacy).unwrap();
        assert_eq!(access, Access::ReadWrite);
        assert!(p.style_parts.is_empty());
        assert_eq!(p.version, 2);
        assert_eq!(p.to_json().unwrap(), legacy);
        p.style_parts.insert(
            "captions".into(),
            StyleSource {
                id: "local/title".into(),
                digest: Some("ab".repeat(32)),
            },
        );
        let (mut mixed, access) = Project::from_json_checked(path, &p.to_json().unwrap()).unwrap();
        assert_eq!(access, Access::ReadWrite);
        assert_eq!(mixed.version, 4);
        assert_eq!(mixed.style_parts, p.style_parts);
        mixed.style_parts.clear();
        assert_eq!(mixed.to_json().unwrap(), legacy);
        let source = p.style_parts.get_mut("captions").unwrap();
        source.id = "local/../unsafe".into();
        assert!(p.validate().is_err());
        p.style_parts.get_mut("captions").unwrap().id = "local/ok".into();
        p.style_parts.get_mut("captions").unwrap().digest = Some("bad".into());
        assert!(p.validate().is_err());
    }

    #[test]
    fn project_schema_includes_compositing_and_style() {
        let schema = serde_json::to_value(schemars::schema_for!(Project)).unwrap();
        assert!(schema["properties"].get("style").is_some());
        for name in [
            "Motion",
            "Key",
            "Ease",
            "Blend",
            "Effect",
            "Fx",
            "Fill",
            "Stroke",
            "AppliedStyle",
        ] {
            assert!(schema["$defs"].get(name).is_some(), "missing {name}");
        }
        let item = &schema["$defs"]["Item"];
        for field in ["motion", "effects", "blend"] {
            assert!(item["properties"].get(field).is_some(), "missing {field}");
        }
    }

    #[test]
    fn project_schema_matches_its_snapshot() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/project.schema.json");
        let schema = serde_json::to_string_pretty(&schemars::schema_for!(Project)).unwrap() + "\n";
        if std::env::var_os("VEECUT_BLESS").is_some() {
            std::fs::write(&path, &schema).unwrap();
        }
        let snapshot = std::fs::read_to_string(&path).unwrap_or_default();
        // Older builds drop fields they do not know when they save. A new or changed field must
        // first decide whether `save_version` reports a higher version for it, so those builds
        // refuse the file instead.
        assert!(
            snapshot == schema,
            "the project schema no longer matches {}. Decide whether `save_version` needs a higher version for the change, then accept the schema with `VEECUT_BLESS=1 cargo test -p veecut-engine project_schema`",
            path.display()
        );
    }

    #[test]
    fn loading_and_saving_keeps_every_digit_of_a_number() {
        // Times that come out of arithmetic need up to 17 digits. A parser that is one unit off
        // in the last place saves them back as other numbers, so an edit that changes nothing
        // would rewrite the file and add an undo step.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROJECT_FILE);
        let mut project = Project::new("t", VideoKind::Explainer, Canvas::landscape());
        // In time order, the way a loaded project keeps its markers.
        for at in [
            0.20000000000000107,
            0.1 + 0.2,
            0.9199999999999999,
            1.1600000000000001,
        ] {
            project.markers.push(Marker {
                at,
                note: "n".into(),
                done: false,
                region: None,
                items: Vec::new(),
                words: Vec::new(),
            });
        }
        project.save(&path).unwrap();
        let saved = std::fs::read(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded, project);
        loaded.save(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), saved);
    }

    #[test]
    fn a_project_from_a_newer_veecut_gets_the_upgrade_message() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROJECT_FILE);
        let mut json =
            serde_json::to_value(Project::new("t", VideoKind::Explainer, Canvas::landscape()))
                .unwrap();
        json["tracks"][1]["items"] = serde_json::json!([
            {"id": "s", "start": 0.0, "duration": 1.0, "type": "sparkle"}
        ]);
        json["version"] = (PROJECT_VERSION + 1).into();
        std::fs::write(&path, json.to_string()).unwrap();
        for error in [
            Project::load(&path).unwrap_err(),
            Project::load_checked(&path).unwrap_err(),
        ] {
            let error = format!("{error:#}");
            assert!(
                error.contains("was saved by a newer VeeCut") && !error.contains("not a valid"),
                "{error}"
            );
        }
        // The same new item type without a version bump still points at an update.
        json["version"] = PROJECT_VERSION.into();
        std::fs::write(&path, json.to_string()).unwrap();
        let error = Project::load(&path).unwrap_err().to_string();
        assert!(
            error.contains("is not a valid VeeCut project") && error.contains("newer VeeCut"),
            "{error}"
        );
    }

    #[test]
    fn known_defaults_load_read_write_and_unknown_keys_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROJECT_FILE);
        let mut json =
            serde_json::to_value(Project::new("t", VideoKind::Explainer, Canvas::landscape()))
                .unwrap();
        // Known keys written out at the defaults the serializer leaves out, as hand-edited files
        // and other tools do. The items are out of start order on purpose: `normalize` sorts them,
        // which must not look like a dropped key.
        json["markers"] = serde_json::json!([]);
        json["style"] = serde_json::json!(null);
        json["tracks"][2]["items"] = serde_json::json!([
            {"id": "b", "start": 2.0, "duration": 1.0, "type": "text", "text": "b",
             "motion": null, "effects": [], "blend": "normal", "style": {"font": null},
             "position": {"x": 0.5, "y": 0.2}},
            {"id": "a", "start": 0.0, "duration": 1.0, "type": "text", "text": "a"}
        ]);
        std::fs::write(&path, json.to_string()).unwrap();
        let (project, access) = Project::load_checked(&path).unwrap();
        assert_eq!(access, Access::ReadWrite);
        assert_eq!(project, Project::load(&path).unwrap());

        json["tracks"][2]["items"][0]["glow"] = serde_json::json!({ "radius": 0.2 });
        std::fs::write(&path, json.to_string()).unwrap();
        assert_eq!(
            Project::load_checked(&path).unwrap().1,
            Access::ReadOnly {
                field: "/tracks/2/items/0/glow".into()
            }
        );
        assert_eq!(
            Project::load(&path).unwrap(),
            project,
            "load still ignores the field"
        );
    }

    #[test]
    fn saving_over_a_file_reports_what_it_would_drop() {
        let path = Path::new(PROJECT_FILE);
        let mut json =
            serde_json::to_value(Project::new("t", VideoKind::Explainer, Canvas::landscape()))
                .unwrap();
        json["markers"] = serde_json::json!([]);
        let dropped = |json: &serde_json::Value| Project::dropped_on_save(path, &json.to_string());
        assert_eq!(dropped(&json).unwrap(), None);
        json["glow"] = serde_json::json!(true);
        assert_eq!(dropped(&json).unwrap(), Some("/glow".into()));
        json["version"] = (PROJECT_VERSION + 1).into();
        assert!(dropped(&json).is_err());
        // Not a project at all: a save keeps it as an undo step and replaces it.
        assert_eq!(Project::dropped_on_save(path, "{\"half\": ").unwrap(), None);
    }

    #[test]
    fn ken_burns_validates_and_defaults_legacy_json() {
        let mut p = Project::new("motion", VideoKind::Explainer, Canvas::landscape());
        p.assets.push(asset("a", 60.0));
        p.main_mut().items.push(clip_item("clip", 0.0, 4.0));
        let legacy: KenBurns =
            serde_json::from_str(r#"{"from_scale":1.0,"to_scale":1.12}"#).unwrap();
        assert!(!legacy.smooth);
        assert_eq!(legacy.phase, [0.0, 1.0]);
        p.main_mut().items[0].clip_mut().unwrap().ken_burns = Some(legacy.clone());
        p.validate().unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Project>(&json).unwrap(), p);
        for phase in [[-0.1, 1.0], [0.8, 0.2], [0.0, 1.1], [f32::NAN, 1.0]] {
            let kb = p.main_mut().items[0]
                .clip_mut()
                .unwrap()
                .ken_burns
                .as_mut()
                .unwrap();
            *kb = legacy.clone();
            kb.phase = phase;
            assert!(p.validate().is_err());
        }
        for scale in [0.0, -1.0, f32::INFINITY, f32::NAN] {
            let kb = p.main_mut().items[0]
                .clip_mut()
                .unwrap()
                .ken_burns
                .as_mut()
                .unwrap();
            *kb = legacy.clone();
            kb.to_scale = scale;
            assert!(p.validate().is_err());
        }
        let kb = p.main_mut().items[0]
            .clip_mut()
            .unwrap()
            .ken_burns
            .as_mut()
            .unwrap();
        *kb = legacy;
        kb.to_focus = Some(Point::new(f32::NAN, 0.5));
        assert!(p.validate().is_err());
    }

    fn asset(id: &str, duration: f64) -> Asset {
        Asset {
            id: id.into(),
            path: format!("{id}.mp4").into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        }
    }

    fn clip_item(id: &str, src_in: f64, duration: f64) -> Item {
        Item::new(id, 0.0, duration, ItemBody::Clip(Clip::new("a", src_in)))
    }

    #[test]
    fn main_track_is_magnetic_and_crossfades_overlap() {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(asset("a", 60.0));
        p.main_mut().items = vec![clip_item("c1", 0.0, 4.0), clip_item("c2", 10.0, 2.0)];
        p.normalize();
        assert_eq!(p.main().items[1].start, 4.0);
        p.main_mut().items[1].clip_mut().unwrap().transition = Some(Transition {
            kind: TransitionKind::Crossfade,
            duration: 0.5,
        });
        p.normalize();
        assert_eq!(p.main().items[1].start, 3.5);
        assert_eq!(p.duration(), 5.5);
        assert_eq!(p.source_to_timeline("a", 11.0), Some(4.5));
        assert_eq!(p.source_to_timeline("a", 5.0), None);
        assert_eq!(
            p.source_to_timeline("a", 3.6),
            None,
            "borrowed for the blend"
        );
        p.validate().unwrap();
    }

    #[test]
    fn json_round_trip_and_new_ids() {
        let mut p = Project::new("t", VideoKind::Tutorial, Canvas::landscape());
        p.assets.push(asset("a", 60.0));
        p.main_mut().items.push(clip_item("clip-3", 0.0, 5.0));
        assert_eq!(p.new_id("clip"), "clip-4");
        let json = serde_json::to_string(&p).unwrap();
        let back: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        assert!(Color::parse("#ffd400").is_ok() && Color::parse("ffd40").is_err());
        assert_eq!(
            VideoKind::from_slug("music_video"),
            Some(VideoKind::MusicVideo)
        );
    }

    #[test]
    fn validation_explains_problems() {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.main_mut().items.push(clip_item("c1", 0.0, 5.0));
        let err = p.validate().unwrap_err().to_string();
        assert!(err.contains("does not have"), "{err}");
        p.assets.push(asset("a", 3.0));
        let err = p.validate().unwrap_err().to_string();
        assert!(err.contains("past the end"), "{err}");
    }

    #[test]
    fn face_boxes_are_optional_and_set_through_the_op() {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(asset("a", 60.0));
        // A project from before face boxes loads as before and is saved without the field.
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("faces"));
        assert!(
            serde_json::from_str::<Project>(&json)
                .unwrap()
                .faces
                .is_empty()
        );
        let face = FaceSample {
            t: 0.5,
            x: 0.4,
            y: 0.2,
            w: 0.2,
            h: 0.3,
        };
        crate::ops::apply(
            &mut p,
            &crate::ops::Op::Set {
                path: "/faces".into(),
                value: serde_json::json!({ "a": [face] }),
            },
        )
        .unwrap();
        assert_eq!(p.faces["a"], vec![face]);
        let back: Project = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    /// A project like the ones the recipes write: main clips at the editor's slowest speed and
    /// the tutorial recipe's fastest, a hook, a caption page, a punch-in, a ducked music bed with
    /// fades, and a review note pinned off the timeline at -1.
    fn recipe_project() -> Project {
        let mut p = Project::new("sample", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(asset("a", 28.0));
        p.assets.push(Asset {
            kind: AssetKind::Audio,
            role: AssetRole::Music,
            ..asset("m", 60.0)
        });
        let ops: Vec<crate::ops::Op> = serde_json::from_value(serde_json::json!([
            {"op": "add_clip", "asset": "a", "duration": 1.0},
            {"op": "add_clip", "asset": "a", "src_in": 10.0, "duration": 2.0},
            {"op": "add_clip", "asset": "a", "src_in": 26.0, "duration": 1.0},
            {"op": "patch", "item": "clip-2", "patch": {"speed": 8.0}},
            {"op": "patch", "item": "clip-3", "patch": {"speed": 0.1, "duration": 10.0}},
            {"op": "add_text", "text": "Watch this", "start": 0.0, "duration": 2.0, "preset": "hook"},
            {"op": "add_item", "track": "captions", "item": {"id": "cap-1", "start": 0.0,
                "duration": 1.0, "type": "caption", "words": [{"text": "Hello", "start": 0.0, "end": 0.4}]}},
            {"op": "add_zoom", "at": 0.5, "duration": 0.5},
            {"op": "add_clip", "asset": "m", "track": "music", "start": 0.0, "duration": 13.0,
                "volume": 0.28, "duck": true},
            {"op": "patch", "item": "clip-4", "patch": {"fade_in": 1.5, "fade_out": 1.5}},
            {"op": "add_marker", "at": -1.0, "note": "Auto-edit review: Caption hidden at 2.0 s."},
        ]))
        .unwrap();
        crate::ops::apply_all(&mut p, &ops).unwrap();
        p
    }

    /// `recipe_project` with a picture `pic` and a clip `over` of `a` on the B-roll track. None of
    /// it is newer than format 1.
    fn format_5_base() -> Project {
        let mut p = recipe_project();
        p.assets.push(Asset {
            kind: AssetKind::Image,
            role: AssetRole::Image,
            has_audio: false,
            ..asset("pic", 0.0)
        });
        p.tracks[1].items.push(clip_item("over", 2.0, 1.0));
        assert_eq!(p.save_version(), 1);
        p
    }

    fn change(p: &mut Project, op: serde_json::Value) -> Result<crate::ops::Applied> {
        crate::ops::apply(p, &serde_json::from_value(op).unwrap())
    }

    fn lut_asset() -> Asset {
        Asset {
            kind: AssetKind::Lut,
            ..asset("lut", 0.0)
        }
    }

    #[test]
    fn a_file_from_0_3_1_saves_byte_for_byte() {
        // Written by VeeCut 0.3.1 with every kind of item and most optional fields.
        let text = include_str!("testdata/project-v4.json");
        let (project, access) = Project::from_json_checked(Path::new("p.json"), text).unwrap();
        assert_eq!((project.version, access), (4, Access::ReadWrite));
        assert!(project.to_json().unwrap() == text, "the saved bytes differ");
    }

    #[test]
    fn everything_new_in_format_5_round_trips_and_raises_the_version() {
        use serde_json::json;
        let patch = |item: &str, patch| json!({"op": "patch", "item": item, "patch": patch});
        let set = |path: &str, value| json!({"op": "set", "path": path, "value": value});
        let mut ops = vec![
            set("/canvas/backdrop", json!({"blur": {"amount": 0.6}})),
            set("/canvas/backdrop", json!({"image": {"asset": "pic"}})),
            set(
                "/canvas/backdrop",
                json!({"gradient": {"from": "#101820", "to": "#F2E6CB"}}),
            ),
            set("/look/filter", json!({"look": "golden"})),
            set("/tracks/2/locked", json!(true)),
            set("/assets/-", json!(lut_asset())),
            patch("text-1", json!({"group": "intro"})),
            patch(
                "clip-1",
                json!({"motion": {"keys": [{"t": 0.0, "scale": 0.8}]}}),
            ),
            patch("clip-1", json!({"effects": [{"fx": "blur"}]})),
            patch("over", json!({"flip_x": true})),
            patch("over", json!({"flip_y": true})),
            patch(
                "over",
                json!({"crop": {"x": 0.35, "y": 0.0, "w": 0.65, "h": 0.05}}),
            ),
            patch("over", json!({"tune": {"tint": -1.0, "sharpen": 1.0}})),
            patch("over", json!({"filter": {"look": "noir", "amount": 0.5}})),
            patch("over", json!({"shape": {"kind": "heart", "feather": 0.2}})),
            patch("over", json!({"key": {}})),
            patch("over", json!({"heard": true})),
            patch("clip-1", json!({"clean": 0.0})),
            patch("clip-4", json!({"voice": "robot"})),
            patch("over", json!({"anim": {"enter": "pop", "repeat": "float"}})),
            patch("text-1", json!({"anim_loop": "wiggle"})),
            patch("text-1", json!({"anim_secs": 0.1})),
        ];
        // Variants: how many each list had before format 5, then the ones since.
        let slugs = |list: serde_json::Value| list.as_array().unwrap().clone();
        for slug in slugs(json!(Fx::ALL)).split_off(10) {
            ops.push(patch("over", json!({"effects": [{"fx": slug}]})));
        }
        for slug in slugs(json!(TransitionKind::ALL)).split_off(9) {
            ops.push(patch(
                "clip-2",
                json!({"transition": {"kind": slug, "duration": 0.2}}),
            ));
        }
        for slug in slugs(json!(Blend::ALL)).split_off(5) {
            ops.push(patch("over", json!({"blend": slug})));
        }
        for slug in slugs(json!(Anim::ALL)).split_off(9) {
            ops.push(patch("text-1", json!({"anim_out": slug})));
        }
        for slug in slugs(json!(ShapeKind::ALL)).split_off(3) {
            ops.push(json!({"op": "add_item", "track": "broll", "item":
                {"id": "s", "start": 0.0, "duration": 1.0, "type": "shape", "kind": slug}}));
        }
        let base = format_5_base();
        for op in ops {
            let mut p = base.clone();
            change(&mut p, op.clone()).unwrap_or_else(|error| panic!("{op}: {error:#}"));
            assert_ne!(p, base, "{op} changed nothing");
            assert_eq!(p.version, 5, "{op}");
            let saved = p.to_json().unwrap();
            let (back, access) = Project::from_json_checked(Path::new("p.json"), &saved).unwrap();
            assert_eq!(access, Access::ReadWrite, "{op}");
            assert_eq!(back, p, "{op}");
            assert_eq!(back.to_json().unwrap(), saved, "{op}");
        }
        // What older builds have keeps its older version, up to the last variant they know.
        for op in [
            patch("over", json!({"effects": [{"fx": Fx::ALL[9]}]})),
            patch("over", json!({"blend": Blend::ALL[4]})),
            patch(
                "over",
                json!({"transition": {"kind": TransitionKind::ALL[8], "duration": 0.2}}),
            ),
            patch("text-1", json!({"anim_in": Anim::ALL[8]})),
            json!({"op": "add_item", "track": "broll", "item": {"id": "s", "start": 0.0,
                "duration": 1.0, "type": "shape", "kind": ShapeKind::ALL[2]}}),
        ] {
            let mut p = base.clone();
            change(&mut p, op.clone()).unwrap();
            assert!(p.version < 3, "{op} saves version {}", p.version);
        }
    }

    #[test]
    fn a_filter_reads_a_lut_file_and_nothing_else_does() {
        use serde_json::json;
        let mut p = format_5_base();
        p.assets.push(lut_asset());
        let filter = |asset: &str| json!({"look": {"lut": {"asset": asset}}});
        let on_look = |asset| json!({"op": "set", "path": "/look/filter", "value": filter(asset)});
        let on_clip =
            |asset| json!({"op": "patch", "item": "over", "patch": {"filter": filter(asset)}});
        change(&mut p, on_look("lut")).unwrap();
        change(&mut p, on_clip("lut")).unwrap();
        // A merge patch goes back from the file to a built-in look and the other way round.
        let builtin = json!({"op": "patch", "item": "over", "patch": {"filter": {"look": "mint"}}});
        change(&mut p, builtin).unwrap();
        change(&mut p, on_clip("lut")).unwrap();
        for (op, pointer, why) in [
            (
                on_look("gone"),
                "/look/filter/look/lut/asset",
                "not in the project",
            ),
            (on_look("pic"), "/look/filter/look/lut/asset", "not a .cube"),
            (
                on_clip("a"),
                "/tracks/1/items/0/filter/look/lut/asset",
                "not a .cube",
            ),
            (
                json!({"op": "patch", "item": "over", "patch": {"asset": "lut"}}),
                "/tracks/1/items/0/asset",
                "cannot play",
            ),
            (
                json!({"op": "set", "path": "/canvas/backdrop", "value": {"image": {"asset": "lut"}}}),
                "/canvas/backdrop/image/asset",
                "not a picture",
            ),
            (
                json!({"op": "set", "path": "/canvas/backdrop", "value": {"image": {"asset": "gone"}}}),
                "/canvas/backdrop/image/asset",
                "not in the project",
            ),
        ] {
            let error = format!("{:#}", change(&mut p, op.clone()).unwrap_err());
            assert!(
                error.contains(pointer) && error.contains(why),
                "{op}: {error}"
            );
        }
        let error = change(&mut p, json!({"op": "add_clip", "asset": "lut"})).unwrap_err();
        assert!(error.to_string().contains("filter"), "{error}");
    }

    #[test]
    fn format_5_numbers_outside_their_range_are_refused_with_their_path() {
        use serde_json::json;
        let base = format_5_base();
        // (item, field, just inside, just outside, the pointer under the item)
        for (item, field, inside, outside, pointer) in [
            (
                "over",
                "crop",
                json!({"x": 0.95, "y": 0.0, "w": 0.05, "h": 1.0}),
                json!({"x": 0.95, "y": 0.0, "w": 0.049, "h": 1.0}),
                "crop",
            ),
            (
                "over",
                "crop",
                json!({"x": 0.5, "y": 0.5, "w": 0.5, "h": 0.5}),
                json!({"x": 0.5, "y": 0.51, "w": 0.5, "h": 0.5}),
                "crop",
            ),
            (
                "over",
                "tune",
                json!({"brightness": -1.0, "shadows": 1.0}),
                json!({"shadows": 1.01}),
                "tune/shadows",
            ),
            (
                "over",
                "tune",
                json!({"fade": 0.0}),
                json!({"fade": -0.01}),
                "tune/fade",
            ),
            (
                "over",
                "filter",
                json!({"look": "film", "amount": 0.0}),
                json!({"look": "film", "amount": 1.01}),
                "filter/amount",
            ),
            (
                "over",
                "shape",
                json!({"width": 2.0, "height": 0.01, "center": {"x": 0.0, "y": 1.0}}),
                json!({"height": 0.0}),
                "shape/height",
            ),
            (
                "over",
                "shape",
                json!({"kind": "band"}),
                json!({"center": {"x": 1.1, "y": 0.5}}),
                "shape/center/x",
            ),
            (
                "over",
                "key",
                json!({"color": "#0000FF", "smooth": 1.0}),
                json!({"similarity": 1.5}),
                "key/similarity",
            ),
            ("over", "clean", json!(1.0), json!(1.1), "clean"),
            (
                "over",
                "anim",
                json!({"seconds": 3.0, "loop_seconds": 0.2}),
                json!({"seconds": 0.05}),
                "anim/seconds",
            ),
            (
                "over",
                "anim",
                json!({"seconds": 0.1, "loop_seconds": 10.0}),
                json!({"loop_seconds": 10.5}),
                "anim/loop_seconds",
            ),
            ("text-1", "anim_secs", json!(3.0), json!(3.1), "anim_secs"),
            ("text-1", "group", json!("a"), json!("  "), "group"),
        ] {
            let patch = |value: &serde_json::Value| json!({"op": "patch", "item": item, "patch": {field: value}});
            let mut p = base.clone();
            change(&mut p, patch(&inside)).unwrap_or_else(|e| panic!("{field} {inside}: {e:#}"));
            let before = p.clone();
            let error = format!("{:#}", change(&mut p, patch(&outside)).unwrap_err());
            let (ti, ii) = p.find(item).unwrap();
            let at = format!("at /tracks/{ti}/items/{ii}/{pointer}: ");
            assert!(error.contains(&at), "{field} {outside}: {error}");
            assert_eq!(p, before);
        }
        let mut p = base.clone();
        let blur =
            json!({"op": "set", "path": "/canvas/backdrop", "value": {"blur": {"amount": 2.0}}});
        let error = format!("{:#}", change(&mut p, blur).unwrap_err());
        assert!(
            error.contains("at /canvas/backdrop/blur/amount: "),
            "{error}"
        );
        // `heard` switches an overlay clip's sound on; anywhere else it would mean nothing.
        for item in ["clip-1", "clip-4"] {
            let heard = json!({"op": "patch", "item": item, "patch": {"heard": true}});
            let error = format!("{:#}", change(&mut p, heard).unwrap_err());
            assert!(error.contains("/heard: "), "{error}");
        }
        let blend = json!({"op": "patch", "item": "clip-1", "patch": {"blend": "screen"}});
        let error = format!("{:#}", change(&mut p, blend).unwrap_err());
        assert!(error.contains("/tracks/0/items/0/blend: "), "{error}");
    }

    #[test]
    fn locked_tracks_and_groups_never_stop_an_op() {
        use serde_json::json;
        let mut p = format_5_base();
        for op in [
            json!({"op": "set", "path": "/tracks/1/locked", "value": true}),
            json!({"op": "patch", "item": "over", "patch": {"group": "g", "heard": true}}),
            json!({"op": "move", "item": "over", "start": 4.0}),
            json!({"op": "cut_range", "from": 1.0, "to": 2.0}),
            json!({"op": "duplicate", "item": "over"}),
        ] {
            change(&mut p, op.clone()).unwrap_or_else(|error| panic!("{op}: {error:#}"));
        }
        let [over, copy] = p.tracks[1].items.as_slice() else {
            panic!("{:?}", p.tracks[1].items);
        };
        assert_eq!((over.start, over.group.as_deref()), (3.0, Some("g")));
        assert_eq!(copy.group, None, "a copy does not move with the original");
        // On the main track the clip plays its sound anyway, so the switch does not block a move.
        change(
            &mut p,
            json!({"op": "move", "item": "over", "track": "main"}),
        )
        .unwrap();
        assert!(!p.item("over").unwrap().clip().unwrap().heard);
        change(&mut p, json!({"op": "delete", "item": "over"})).unwrap();
    }

    #[test]
    fn projects_the_recipes_write_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROJECT_FILE);
        let project = recipe_project();
        project.save(&path).unwrap();
        assert_eq!(Project::load(&path).unwrap(), project);
    }

    #[test]
    fn loading_refuses_values_no_render_can_use() {
        use serde_json::{Value, json};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROJECT_FILE);
        let saved = serde_json::to_value(recipe_project()).unwrap();
        let load = |change: &dyn Fn(&mut Value)| {
            let mut json = saved.clone();
            change(&mut json);
            std::fs::write(&path, json.to_string()).unwrap();
            Project::load(&path)
        };
        let refused = |change: &dyn Fn(&mut Value), pointer: &str| {
            let error = format!("{:#}", load(change).unwrap_err());
            assert!(
                error.contains(&path.display().to_string()) && error.contains(pointer),
                "{pointer}: {error}"
            );
        };
        // (value, just inside, just outside, the pointer the refusal names)
        let bounds = [
            ("/canvas/width", json!(8192), json!(8194), "/canvas/width"),
            ("/canvas/width", json!(16), json!(0), "/canvas/width"),
            ("/canvas/height", json!(8192), json!(8194), "/canvas/height"),
            (
                "/tracks/0/items/0/speed",
                json!(0.05),
                json!(0.049),
                "/tracks/0/items/0/speed",
            ),
            (
                "/tracks/0/items/0/speed",
                json!(16.0),
                json!(16.01),
                "/tracks/0/items/0/speed",
            ),
            (
                "/tracks/4/items/0/volume",
                json!(0.0),
                json!(-0.01),
                "/tracks/4/items/0/volume",
            ),
            (
                "/tracks/4/items/0/fade_in",
                json!(0.0),
                json!(-0.01),
                "/tracks/4/items/0/fade_in",
            ),
            (
                "/tracks/2/items/0/start",
                json!(0.0),
                json!(-0.001),
                "/tracks/2/items/0/start",
            ),
            (
                "/tracks/2/items/0/start",
                json!(86398.0),
                json!(86400.5),
                "/tracks/2/items/0/start",
            ),
            (
                "/tracks/2/items/0/start",
                json!(86398.0),
                json!(86398.001),
                "/tracks/2/items/0/duration",
            ),
            (
                "/tracks/2/items/0/duration",
                json!(0.001),
                json!(0.0),
                "/tracks/2/items/0/duration",
            ),
            (
                "/tracks/0/items/0/duration",
                json!(0.5),
                json!(-0.5),
                "/tracks/0/items/0/duration",
            ),
            (
                "/audio/target_lufs",
                json!(-70.0),
                json!(-70.5),
                "/audio/target_lufs",
            ),
            (
                "/audio/target_lufs",
                json!(-5.0),
                json!(-4.5),
                "/audio/target_lufs",
            ),
            (
                "/audio/true_peak_db",
                json!(-9.0),
                json!(-9.5),
                "/audio/true_peak_db",
            ),
            (
                "/audio/true_peak_db",
                json!(0.0),
                json!(0.5),
                "/audio/true_peak_db",
            ),
        ];
        for (at, inside, outside, pointer) in bounds {
            let loaded = load(&|json| *json.pointer_mut(at).unwrap() = inside.clone())
                .unwrap_or_else(|error| panic!("{at} = {inside}: {error:#}"));
            loaded.validate().unwrap();
            refused(
                &|json| *json.pointer_mut(at).unwrap() = outside.clone(),
                pointer,
            );
        }
        // The main track runs back to back, so its durations add up to its end.
        let main_ends_at = |end: f64| {
            move |json: &mut Value| {
                json["assets"][0]["duration"] = json!(1e6);
                json["tracks"][0]["items"][2]["duration"] = json!(end - 3.0);
            }
        };
        load(&main_ends_at(86400.0)).unwrap();
        refused(&main_ends_at(86400.001), "/tracks/0/items/2/duration");
        refused(
            &|json| json["tracks"].as_array_mut().unwrap().swap(0, 1),
            "/tracks/0/kind",
        );
        // Pointers follow the file, not the order loading sorts items into.
        refused(
            &|json| {
                let items = json["tracks"][2]["items"].as_array_mut().unwrap();
                let mut late = items[0].clone();
                late["id"] = json!("late");
                late["start"] = json!(5.0);
                items.insert(0, late);
                items[1]["start"] = json!(-1.0);
            },
            "/tracks/2/items/1/start",
        );
    }
}
