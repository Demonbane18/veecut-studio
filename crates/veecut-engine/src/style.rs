//! The user's style (my-style.toml) and lasting rules learned from notes (my-rules.md).

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::graphics::Graphics;
use crate::project::{Canvas, CaptionMode, Color, LookPreset, Project};

/// The choices from style setup, saved as `my-style.toml`. Missing keys take their defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub format: Format,
    /// Big hook text in the first 3 seconds.
    pub hook: bool,
    pub pace: Pace,
    pub graphics: GraphicsLevel,
    /// Color look: natural, warm, cool, black_white, teal_orange, vivid or matte.
    pub look: LookPreset,
    pub sound: Sound,
    /// Spoken language as a code like `en` or `tl`, or `auto` to detect it.
    pub language: String,
    pub captions: CaptionPrefs,
}

/// Output shape. `both` renders a vertical and a horizontal version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

/// How hard silences and pauses are cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pace {
    /// Cut every breath and pause.
    Tight,
    /// Keep short pauses.
    #[default]
    Natural,
    /// Cut only the pauses of [`LONG_PAUSE`] and more.
    Calm,
}

/// From how many seconds on a pause is one for [`Pace::Calm`].
pub(crate) const LONG_PAUSE: f64 = 1.5;

/// How much motion graphics a recipe adds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsLevel {
    Minimal,
    /// Some motion cards.
    #[default]
    Some,
    Heavy,
}

/// Sound design level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sound {
    VoiceOnly,
    /// Light sound effects.
    #[default]
    Sfx,
    /// Sound effects plus a quiet music bed.
    SfxMusic,
}

/// Caption choices. `position` is `upper`, `middle`, `lower` or the vertical center as a
/// fraction of the frame height; `size` is `small`, `medium`, `large` or a fraction of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptionPrefs {
    /// word_pop, highlight, pills, subtitle or off.
    pub mode: CaptionMode,
    pub position: Placement,
    pub color: Color,
    /// Color of the spoken or key words.
    pub highlight: Color,
    pub size: Size,
    pub font: String,
    pub uppercase: bool,
}

impl Default for CaptionPrefs {
    fn default() -> Self {
        CaptionPrefs {
            mode: CaptionMode::Highlight,
            // Upper third, as in free247editor: clear of the app buttons on Reels and TikTok.
            position: Placement::Named(Spot::Upper),
            color: Color::WHITE,
            highlight: Color::YELLOW,
            size: Size::Named(SizeName::Medium),
            font: "Montserrat".into(),
            uppercase: true,
        }
    }
}

/// A named caption position or an exact fraction of the frame height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Placement {
    Named(Spot),
    Exact(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    Upper,
    Middle,
    Lower,
}

impl Placement {
    /// Vertical center of the caption block as a fraction of the frame height.
    pub fn fraction(self) -> f32 {
        match self {
            Placement::Named(Spot::Upper) => 0.25,
            Placement::Named(Spot::Middle) => 0.5,
            Placement::Named(Spot::Lower) => 0.75,
            Placement::Exact(f) => f.clamp(0.05, 0.95),
        }
    }
}

/// A named caption size or an exact fraction of the frame height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Size {
    Named(SizeName),
    Exact(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeName {
    Small,
    Medium,
    Large,
}

impl Size {
    /// Text height as a fraction of the frame height.
    pub fn fraction(self) -> f32 {
        match self {
            Size::Named(SizeName::Small) => 0.035,
            Size::Named(SizeName::Medium) => 0.045,
            Size::Named(SizeName::Large) => 0.06,
            Size::Exact(f) => f.clamp(0.01, 0.2),
        }
    }
}

impl Default for Style {
    fn default() -> Self {
        Style {
            format: Format::default(),
            hook: true,
            pace: Pace::default(),
            graphics: GraphicsLevel::default(),
            look: LookPreset::default(),
            sound: Sound::default(),
            language: "auto".into(),
            captions: CaptionPrefs::default(),
        }
    }
}

const STYLE_HEADER: &str = "# Your VeeCut style. Every option is explained in\n# .agents/skills/veecut/reference/style-setup.md\n\n";

impl Style {
    /// Reads `my-style.toml`; defaults when the file does not exist.
    pub fn load(path: &Path) -> Result<Style> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).with_context(|| {
                format!("{} is not valid; fix the line named above", path.display())
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Style::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = STYLE_HEADER.to_string() + &toml::to_string_pretty(self)?;
        crate::fsutil::write_atomic(path, text.as_bytes())
    }

    /// Changes one setting by its name in `my-style.toml`, such as `captions.size`, to a value as
    /// typed. A wrong name or value changes nothing, and the error says what fits.
    pub fn set(path: &Path, key: &str, value: &str) -> Result<()> {
        let mut table = toml::Table::try_from(Self::load(path)?)?;
        let (section, name) = key.split_once('.').unwrap_or(("", key));
        let place = match section {
            "" => Some(&mut table),
            section => table.get_mut(section).and_then(toml::Value::as_table_mut),
        };
        let Some(slot) = place
            .and_then(|t| t.get_mut(name))
            .filter(|v| !v.is_table())
        else {
            let mut names = Vec::new();
            for (name, value) in &table {
                match value.as_table() {
                    Some(inner) => names.extend(inner.keys().map(|key| format!("{name}.{key}"))),
                    None => names.push(name.clone()),
                }
            }
            bail!("{key} is not a setting; use one of: {}", names.join(", "));
        };
        // A number or true and false as such; anything else is text.
        *slot = toml::from_str::<toml::Table>(&format!("v = {value}"))
            .ok()
            .and_then(|mut table| table.remove("v"))
            .unwrap_or_else(|| toml::Value::String(value.into()));
        let style = table
            .try_into::<Style>()
            .map_err(|e| e.message().to_owned());
        // A size or place outside the picture would quietly become the nearest one inside, and no
        // recording could be listened to in a language that is none.
        let fits = |style: &Style| match (key, &style.captions) {
            ("language", _) => {
                style.language == "auto" || crate::transcribe::hears(&style.language)
            }
            ("captions.size", c) => !matches!(c.size, Size::Exact(f) if f != c.size.fraction()),
            ("captions.position", c) => {
                !matches!(c.position, Placement::Exact(f) if f != c.position.fraction())
            }
            ("captions.font", c) => Graphics::new().has_font(&c.font),
            _ => true,
        };
        let why = match style {
            Ok(style) if fits(&style) => return style.save(path),
            Ok(_) => String::new(),
            Err(why) => why,
        };
        let choices = match key {
            "language" => "auto, or a code such as en, or tl for Tagalog and Taglish",
            "captions.size" => "small, medium, large or a part of the height, from 0.01 to 0.2",
            "captions.position" => {
                "upper, middle, lower or a part of the height, from 0.05 (top) to 0.95"
            }
            "captions.color" | "captions.highlight" => "a color such as #FFD400",
            "captions.font" => "a font that `veecut fonts` lists",
            _ if why.ends_with("a boolean") => "true or false",
            // The error lists the names this setting takes.
            _ => &why
                .rsplit_once("expected ")
                .map_or(why.as_str(), |(_, names)| {
                    names.trim_start_matches("one of ")
                })
                .replace('`', ""),
        };
        bail!("{key} cannot be {value}; use {choices}")
    }

    /// Output canvases for the format: one, or vertical then horizontal for `both`.
    pub fn canvases(&self) -> Vec<Canvas> {
        match self.format {
            Format::Vertical => vec![Canvas::vertical()],
            Format::Horizontal => vec![Canvas::landscape()],
            Format::Both => vec![Canvas::vertical(), Canvas::landscape()],
        }
    }

    /// Sets the project's caption style, look and canvas size (the first of [`Style::canvases`]).
    /// Frame rate and background stay as they are.
    pub fn apply_to(&self, project: &mut Project) {
        let c = &self.captions;
        let style = &mut project.captions;
        style.mode = c.mode;
        style.position = c.position.fraction();
        style.color = c.color;
        style.highlight = c.highlight;
        style.size = c.size.fraction();
        style.font = c.font.clone();
        style.uppercase = c.uppercase;
        project.look.preset = self.look;
        let canvas = &self.canvases()[0];
        project.canvas.width = canvas.width;
        project.canvas.height = canvas.height;
    }

    pub fn pace(&self) -> Pace {
        self.pace
    }

    pub fn graphics(&self) -> GraphicsLevel {
        self.graphics
    }

    pub fn sound(&self) -> Sound {
        self.sound
    }

    pub fn hook(&self) -> bool {
        self.hook
    }
}

pub(crate) const RULES_HEADER: &str = "# My rules\n\nLasting rules VeeCut learned from your notes. They beat my-style.toml on every edit.\nEdit or delete any line.\n\n";

/// Appends `- <rule> ("<user words>", YYYY-MM-DD)` to `my-rules.md`, creating it when missing.
pub fn add_rule(path: &Path, rule: &str, user_words: &str) -> Result<()> {
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let rule = one_line(rule);
    if rule.is_empty() {
        bail!("the rule is empty; describe what to do on every edit");
    }
    let words = one_line(user_words).replace('"', "'");
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut text = existing;
    if text.is_empty() {
        text.push_str(RULES_HEADER);
    } else if !text.ends_with('\n') {
        text.push('\n');
    }
    let date = chrono::Local::now().format("%Y-%m-%d");
    text.push_str(&format!("- {rule} (\"{words}\", {date})\n"));
    crate::fsutil::write_atomic(path, text.as_bytes())
}

/// The bullet lines of `my-rules.md` without their `- ` marker. Empty when the file is missing.
pub fn rules(path: &Path) -> Result<Vec<String>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    Ok(text
        .lines()
        .filter_map(|l| {
            l.trim_start()
                .strip_prefix("- ")
                .or_else(|| l.trim_start().strip_prefix("* "))
        })
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_reads_named_and_exact_choices() {
        let style: Style = toml::from_str(
            "format = \"both\"\npace = \"tight\"\nsound = \"voice_only\"\n[captions]\nposition = 0.4\nsize = \"large\"\ncolor = \"#FF0000\"\n",
        )
        .unwrap();
        assert_eq!(style.format, Format::Both);
        assert_eq!(style.pace(), Pace::Tight);
        assert_eq!(style.sound(), Sound::VoiceOnly);
        assert_eq!(style.graphics(), GraphicsLevel::Some);
        assert_eq!(style.captions.position.fraction(), 0.4);
        assert_eq!(style.captions.size.fraction(), 0.06);
        let mut project = Project::new("t", Default::default(), Canvas::landscape());
        style.apply_to(&mut project);
        assert_eq!((project.canvas.width, project.canvas.height), (1080, 1920));
        assert_eq!(project.captions.color, Color::rgb(255, 0, 0));
        let round: Style = toml::from_str(&toml::to_string_pretty(&style).unwrap()).unwrap();
        assert_eq!(round, style);
    }

    #[test]
    fn a_setting_that_does_not_fit_changes_nothing_and_says_what_does() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my-style.toml");
        for (key, value) in [
            ("pace", "tight"),
            ("hook", "false"),
            ("captions.size", "0.06"),
            ("captions.position", "lower"),
            ("captions.color", "#FFD400"),
            ("captions.font", "anton"),
        ] {
            Style::set(&path, key, value).unwrap();
        }
        let style = Style::load(&path).unwrap();
        assert_eq!((style.pace, style.hook), (Pace::Tight, false));
        assert_eq!(style.captions.size, Size::Exact(0.06));
        assert_eq!(style.captions.font, "anton");

        let saved = std::fs::read(&path).unwrap();
        for (key, value, fits) in [
            ("format", "sideways", "use vertical, horizontal, both"),
            ("pace", "quick", "use tight, natural, calm"),
            ("captions.mode", "loud", "word_pop, highlight"),
            ("captions.uppercase", "maybe", "use true or false"),
            ("captions.size", "big", "small, medium, large"),
            // Past the edge of the picture: it would have been drawn at another size.
            ("captions.size", "9", "from 0.01 to 0.2"),
            ("captions.position", "2", "upper, middle, lower"),
            ("captions.color", "blurple", "#FFD400"),
            ("captions.font", "No Such Font", "veecut fonts"),
            ("captions.sise", "0.06", "captions.size"),
            ("captions", "Anton", "captions.font"),
            ("sounds", "sfx", "sound"),
        ] {
            let error = Style::set(&path, key, value).unwrap_err().to_string();
            assert!(error.contains(fits), "{error}");
            assert!(!error.contains("TOML") && !error.contains('\n'), "{error}");
            assert_eq!(std::fs::read(&path).unwrap(), saved, "{key} {value}");
        }
    }
}
