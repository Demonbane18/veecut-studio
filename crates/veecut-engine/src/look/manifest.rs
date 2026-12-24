//! Pack parsing and compatibility.
use crate::project::{
    Anim, Blend, Canvas, Color, Fit, Look, Motion, Point, TextPreset, TextStyle, TransitionKind,
    Treatment, VideoKind,
};
use crate::recipes::ExplainerMotion;
use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use super::expand::{self, Layer, LayerKind, Slot, Template, Trigger, Words};
use super::sound::check_sound_ref;
pub const LOOK_FILE: &str = "veecut.toml";

/// Features a pack may use that an older VeeCut lacks. A pack lists the ones it uses in
/// `[pack] requires`, and a VeeCut missing one says the style needs a newer VeeCut instead of
/// failing to parse it. Every effect and transition has an entry, as do the native devices
/// (Marker, Meter, the soft mono and pixelate grades and their kit sounds) and everything added
/// after look schema 2: the filter, and the blend modes, shapes and text animations of project
/// format 5. Text presets, grade looks and kit sounds older than look packs need none, nor do the
/// first text animations: every VeeCut that reads looks has them. A new variant, field, kit sound
/// or words filter gets an entry here and a rule in [`LookPack::capabilities`].
pub const CAPS: &[&str] = &[
    "parts_only",
    "motion",
    "shape",
    "adjust",
    "blend",
    "plain_text",
    "triggers",
    "trigger_timing",
    "trigger_phase",
    "slots",
    "words.content",
    "fx.blur",
    "fx.grain",
    "fx.tone",
    "fx.shake",
    "fx.flicker",
    "fx.glow",
    "fx.rgb_split",
    "fx.scanlines",
    "fx.sketch",
    "fx.posterize",
    "fx.vhs",
    "fx.fisheye",
    "fx.mirror",
    "fx.zoom_blur",
    "fx.light_leak",
    "fx.dust",
    "fx.duotone",
    "fx.halftone",
    "fx.bars",
    "fx.pulse",
    "fx.neon",
    "fx.mosaic",
    "fx.vignette",
    "fx.sharpen",
    "fx.smooth_skin",
    "text.marker",
    "text.meter",
    "grade.soft_mono",
    "grade.pixelate",
    "transition.crossfade",
    "transition.dip",
    "transition.flash",
    "transition.negative",
    "transition.glitch",
    "transition.tiles",
    "transition.focus",
    "transition.whip",
    "transition.pixelate",
    "transition.fade_white",
    "transition.blur",
    "transition.slide_left",
    "transition.slide_right",
    "transition.slide_up",
    "transition.slide_down",
    "transition.wipe",
    "transition.circle",
    "transition.split",
    "transition.zoom_in",
    "transition.zoom_out",
    "transition.spin",
    "transition.shake",
    "transition.light_leak",
    "kit.chiptune",
    "kit.coin",
    "kit.blip",
    "kit.tonal_pop",
    "kit.shimmer",
    "kit.forest_night",
    "kit.heart_thud",
    "kit.breath_in",
    "kit.breath_out",
    "kit.twig_snap",
    "filter",
    "blend.darken",
    "blend.lighten",
    "blend.color_dodge",
    "blend.color_burn",
    "blend.hard_light",
    "blend.soft_light",
    "blend.difference",
    "blend.exclusion",
    "blend.hue",
    "blend.saturation",
    "blend.color",
    "blend.luminosity",
    "shape.arrow",
    "shape.star",
    "shape.triangle",
    "shape.heart",
    "shape.bubble",
    "shape.tick",
    "anim.zoom_in",
    "anim.zoom_out",
    "anim.spin",
    "anim.blur",
    "anim.bounce",
    "anim.flip",
    "kit.calm",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Manifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Capabilities from [`CAPS`] the pack needs. `new_skill` and `capture` write every one the
    /// content uses, and `skills check` warns about any left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
}

impl Manifest {
    pub fn missing_capabilities(&self) -> Vec<&str> {
        let mut missing: Vec<_> = self
            .requires
            .iter()
            .map(String::as_str)
            .filter(|cap| !CAPS.contains(cap))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        missing
    }

    pub fn compatibility_error(&self) -> Option<String> {
        let missing = self.missing_capabilities();
        (!missing.is_empty()).then(|| {
            format!(
                "This style needs a newer VeeCut (missing: {})",
                missing.join(", ")
            )
        })
    }
}

/// Reads just `[pack]`; unknown or newer pack sections are ignored.
pub fn manifest(skill_dir: &Path) -> Result<Option<Manifest>> {
    let text = match std::fs::read_to_string(skill_dir.join(LOOK_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    read_manifest(&text)
}

fn read_manifest(text: &str) -> Result<Option<Manifest>> {
    #[derive(Deserialize)]
    struct Header {
        pack: Option<Manifest>,
    }
    Ok(toml::from_str::<Header>(text)?.pack)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LookPack {
    pub schema: u32,
    /// Apply only declared sections; leave the base style and other generated layers alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub parts_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<Manifest>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: BTreeMap<String, Slot>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub motions: BTreeMap<String, Motion>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub templates: BTreeMap<String, Template>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<Trigger>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<VideoKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captions: Option<CaptionPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        serialize_with = "text_overrides::serialize",
        deserialize_with = "text_overrides::deserialize"
    )]
    #[schemars(with = "BTreeMap<String, crate::project::TextStyle>")]
    pub text: BTreeMap<TextPreset, TextStyle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlays: Vec<OverlayLook>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clips: Option<ClipLook>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transitions: Option<TransitionLook>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundLook>,
    /// Files relative to the skill folder. Empty means every `fonts/*.{ttf,otf}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
}

impl LookPack {
    /// The style-block destinations this pack declares content for, in a fixed order: `canvas`
    /// (aspect or background), `look`, `captions`, `text`, `clips`, `transitions`, `overlays`
    /// (fixed overlays or triggers), `music` and `sfx` (text or cut cues). Fonts and media are
    /// dependencies, not sections.
    pub fn sections(&self) -> Vec<&'static str> {
        let sound = self.sound.as_ref();
        let declared = [
            self.aspect.is_some() || self.background.is_some(),
            self.look.is_some(),
            self.captions.is_some(),
            !self.text.is_empty(),
            self.clips.is_some(),
            self.transitions.is_some(),
            !self.overlays.is_empty() || !self.triggers.is_empty(),
            sound.is_some_and(|s| s.music.is_some()),
            sound.is_some_and(|s| s.text.is_some() || s.cut.is_some()),
        ];
        super::SECTION_NAMES
            .into_iter()
            .zip(declared)
            .filter_map(|(name, declared)| declared.then_some(name))
            .collect()
    }

    /// The [`CAPS`] entries the content uses, in table order. A `{var}` token that makes up a
    /// whole value counts as its default; a preset, grade, transition or sound that a slot fills
    /// in at apply time is not seen.
    pub fn capabilities(&self) -> Vec<&'static str> {
        let layers = || self.templates.values().flat_map(|t| &t.layers);
        let layer_uses = |kind: LayerKind, path: &[&str], slug: &str| {
            layers().any(|l| l.kind == kind && layer_text(l, path, &self.vars) == Some(slug))
        };
        let grade = self.clips.as_ref().and_then(|clips| clips.grade.as_ref());
        let sounds = || {
            let pack = self
                .sound
                .iter()
                .flat_map(|s| [&s.text, &s.cut, &s.music])
                .flatten();
            let templates = self
                .templates
                .values()
                .filter_map(|t| t.sound.as_ref())
                .flat_map(|s| s.refs());
            pack.chain(templates).map(|spec| resolved(spec, &self.vars))
        };
        CAPS.iter()
            .copied()
            .filter(|cap| match *cap {
                "parts_only" => self.parts_only,
                "motion" => !self.motions.is_empty() || layers().any(|l| l.motion.is_some()),
                "shape" => layers().any(|l| l.kind == LayerKind::Shape),
                "adjust" => layers().any(|l| l.kind == LayerKind::Adjust),
                "blend" => layers().any(|l| l.blend != Blend::Normal),
                "filter" => self.look.as_ref().is_some_and(|look| look.filter.is_some()),
                "plain_text" => {
                    self.text.contains_key(&TextPreset::Plain)
                        || self.overlays.iter().any(|l| l.preset == TextPreset::Plain)
                        || layers().any(|l| expand::uses_plain(l, &self.vars))
                }
                "triggers" => !self.triggers.is_empty() || !self.templates.is_empty(),
                "trigger_timing" => self
                    .triggers
                    .iter()
                    .any(|t| t.min_word.is_some() || t.end_before.is_some()),
                "trigger_phase" => self.triggers.iter().any(|t| t.phase.is_some()),
                "slots" => !self.slots.is_empty(),
                "words.content" => self.triggers.iter().any(
                    |t| matches!(&t.words, Some(Words::Filter(filter)) if filter == "content"),
                ),
                "grade.pixelate" => {
                    grade.is_some_and(|g| g.pixelate > 0.0)
                        || layers().any(|l| {
                            l.kind == LayerKind::Clip
                                && l.fields
                                    .get("grade")
                                    .and_then(|g| g.get("pixelate"))
                                    .and_then(Value::as_f64)
                                    .is_some_and(|amount| amount > 0.0)
                        })
                }
                name => match name.split_once('.') {
                    Some(("fx", slug)) => layers().any(|l| expand::fx_used(l, slug, &self.vars)),
                    Some(("blend", slug)) => layers().any(|l| slug_of(l.blend) == slug),
                    Some(("shape", slug)) => layer_uses(LayerKind::Shape, &["kind"], slug),
                    Some(("anim", slug)) => {
                        self.overlays
                            .iter()
                            .flat_map(|o| [o.anim_in, o.anim_out])
                            .flatten()
                            .any(|anim| slug_of(anim) == slug)
                            || layer_uses(LayerKind::Text, &["anim_in"], slug)
                            || layer_uses(LayerKind::Text, &["anim_out"], slug)
                    }
                    Some(("text", slug)) => {
                        self.text.keys().any(|preset| slug_of(preset) == slug)
                            || self.overlays.iter().any(|o| slug_of(o.preset) == slug)
                            || layer_uses(LayerKind::Text, &["preset"], slug)
                    }
                    Some(("grade", slug)) => {
                        grade.is_some_and(|g| slug_of(g.look) == slug)
                            || layer_uses(LayerKind::Clip, &["grade", "look"], slug)
                    }
                    Some(("transition", slug)) => {
                        self.transitions
                            .as_ref()
                            .is_some_and(|t| slug_of(t.kind) == slug)
                            || layer_uses(LayerKind::Clip, &["transition", "kind"], slug)
                    }
                    Some(("kit", slug)) => {
                        sounds().any(|spec| spec.strip_prefix("kit:") == Some(slug))
                    }
                    _ => false,
                },
            })
            .collect()
    }

    /// Capabilities the content uses that `[pack] requires` does not list.
    pub fn undeclared_capabilities(&self) -> Vec<&'static str> {
        let declared = self
            .pack
            .as_ref()
            .map_or(&[][..], |pack| pack.requires.as_slice());
        self.capabilities()
            .into_iter()
            .filter(|cap| !declared.iter().any(|have| have == cap))
            .collect()
    }

    /// Adds every capability the content uses to `[pack] requires`, after what it already
    /// declares, so an older VeeCut says what it lacks instead of failing to read the pack.
    pub fn declare_capabilities(&mut self) {
        let missing = self.undeclared_capabilities();
        if !missing.is_empty() {
            self.pack
                .get_or_insert_default()
                .requires
                .extend(missing.into_iter().map(str::to_owned));
        }
    }
}

/// A string at `path` in a template layer's fields, through a whole-value `{var}` token.
fn layer_text<'a>(
    layer: &'a Layer,
    path: &[&str],
    vars: &'a BTreeMap<String, String>,
) -> Option<&'a str> {
    let (first, rest) = path.split_first()?;
    let mut value = layer.fields.get(*first)?;
    for key in rest {
        value = value.get(*key)?;
    }
    Some(resolved(value.as_str()?, vars))
}

/// `text`, or the variable's default when `text` is one whole `{var}` token.
fn resolved<'a>(text: &'a str, vars: &'a BTreeMap<String, String>) -> &'a str {
    text.strip_prefix('{')
        .and_then(|name| name.strip_suffix('}'))
        .and_then(|name| vars.get(name))
        .map_or(text, String::as_str)
}

/// The snake_case name serde writes for a schema value, such as `soft_mono`.
fn slug_of(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(slug)) => slug,
        _ => String::new(),
    }
}

/// Text decoration added by a look. An omitted end follows the project's end on each apply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OverlayLook {
    pub preset: TextPreset,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Point>,
    #[serde(default)]
    pub style: TextStyle,
    #[serde(default)]
    pub start: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_in: Option<Anim>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_out: Option<Anim>,
}

/// Every `CaptionStyle` field, all optional, so a pack can change one without resetting the rest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptionPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<crate::project::CaptionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boxed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ink_on_light: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uppercase: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_words: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipLook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<Treatment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<ExplainerMotion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<Fit>,
    /// Cycle Ken Burns moves on still images without changing motion on video clips.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub still_motions: Vec<ExplainerMotion>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransitionLook {
    pub kind: TransitionKind,
    pub duration: f64,
    #[serde(default = "one_usize")]
    pub every: usize,
}

pub(super) fn one_usize() -> usize {
    1
}

/// Sound refs are a file inside the skill folder or `kit:<sound id>` (`sfx::Sound` snake_case slug).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SoundLook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_db: Option<f32>,
}

mod text_overrides {
    use std::collections::BTreeMap;

    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::project::{TextPreset, TextStyle};

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<TextPreset, TextStyle>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_map(Some(map.len()))?;
        for (preset, style) in map {
            let key = serde_json::to_value(preset).map_err(serde::ser::Error::custom)?;
            let key = key
                .as_str()
                .ok_or_else(|| serde::ser::Error::custom("text preset"))?;
            out.serialize_entry(key, style)?;
        }
        out.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<TextPreset, TextStyle>, D::Error> {
        let raw = BTreeMap::<String, TextStyle>::deserialize(deserializer)?;
        raw.into_iter()
            .map(|(key, style)| {
                let preset = serde_json::from_value(serde_json::Value::String(key.clone()))
                    .map_err(|_| {
                        serde::de::Error::custom(format!("unknown text preset {key:?}"))
                    })?;
                Ok((preset, style))
            })
            .collect()
    }
}

/// Parses `veecut.toml`, checking capabilities before the strict body parse.
pub fn load(skill_dir: &Path) -> Result<LookPack> {
    match load_for_check(skill_dir)? {
        Ok(pack) => Ok(pack),
        Err(manifest) => bail!(
            "{}",
            manifest.compatibility_error().expect("missing capability")
        ),
    }
}

pub(crate) fn load_for_check(skill_dir: &Path) -> Result<std::result::Result<LookPack, Manifest>> {
    let skill_dir = std::path::absolute(skill_dir)
        .with_context(|| format!("resolving {}", skill_dir.display()))?;
    let file = skill_dir.join(LOOK_FILE);
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("skill folder has no {LOOK_FILE}"))?;
    if let Some(pack) = read_manifest(&text)?
        && !pack.missing_capabilities().is_empty()
    {
        return Ok(Err(pack));
    }
    // A pack that uses something newer without declaring it still gets a plain answer.
    parse(&skill_dir, &file, &text)
        .map(Ok)
        .map_err(|error| match unrecognised(&error) {
            Some(name) => error.context(format!(
                "{} uses {name:?}, which this VeeCut does not recognise. The style may need a newer VeeCut: update VeeCut and try again, or correct the name if it is a typo",
                file.display()
            )),
            None => error,
        })
}

/// The name in an "unknown variant or field" error, which a newer VeeCut may know: serde's
/// backquoted form, or this crate's quoted one for look fields, text presets, layer fields, kit
/// sounds and words filters.
fn unrecognised(error: &anyhow::Error) -> Option<String> {
    static NAME: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"unknown (?:variant|field|look field|text preset|layer field|kit sound|words filter) [`"]([^`"]+)[`"]"#,
        )
        .expect("valid pattern")
    });
    error
        .chain()
        .find_map(|cause| Some(NAME.captures(&cause.to_string())?[1].to_owned()))
}

/// The strict parse and every check after it.
fn parse(skill_dir: &Path, file: &Path, text: &str) -> Result<LookPack> {
    reject_unknown_look(text)?;
    let mut pack: LookPack = toml::from_str(text)
        .with_context(|| format!("{} is not a valid look pack", file.display()))?;
    if !matches!(pack.schema, 1 | 2) {
        bail!(
            "{LOOK_FILE} schema is {}; this VeeCut reads schemas 1 and 2",
            pack.schema
        );
    }
    if pack.parts_only && (pack.schema != 2 || pack.sections().is_empty()) {
        bail!("parts_only requires schema 2 and at least one style section");
    }
    if pack.schema == 1
        && (pack.pack.is_some()
            || !pack.vars.is_empty()
            || !pack.slots.is_empty()
            || !pack.motions.is_empty()
            || !pack.templates.is_empty()
            || !pack.triggers.is_empty()
            || pack
                .clips
                .as_ref()
                .is_some_and(|clips| !clips.still_motions.is_empty()))
    {
        bail!("manifest, templates and still treatments require {LOOK_FILE} schema 2");
    }
    if let Some(aspect) = &pack.aspect
        && Canvas::from_aspect(aspect).is_none()
    {
        bail!("aspect {aspect:?} must be 9:16, 16:9, 4:5 or 1:1");
    }
    if let Some(filter) = pack.look.as_ref().and_then(|look| look.filter.as_ref())
        && filter.lut().is_some()
    {
        bail!("a style cannot carry a .cube file; use one of the built-in filter looks");
    }
    if let Some(tr) = &pack.transitions {
        if !tr.duration.is_finite() || tr.duration <= 0.0 {
            bail!("transition duration must be a positive number of seconds");
        }
        if tr.every == 0 {
            bail!("transitions.every must be at least 1");
        }
    }
    for overlay in &pack.overlays {
        if !overlay.start.is_finite()
            || overlay.start < 0.0
            || overlay
                .end
                .is_some_and(|end| !end.is_finite() || end <= overlay.start)
        {
            bail!("overlay times must be finite, with 0 <= start < end");
        }
    }
    if let Some(sound) = &pack.sound {
        for spec in [&sound.text, &sound.cut, &sound.music]
            .into_iter()
            .flatten()
        {
            check_sound_ref(skill_dir, spec)?;
        }
        if sound.music_db.is_some_and(|db| !db.is_finite()) {
            bail!("music_db must be a finite number of dB");
        }
    }
    if pack.fonts.is_empty() {
        pack.fonts = scan_fonts(skill_dir)?;
    }
    for rel in &pack.fonts {
        contained_file(skill_dir, rel)?;
    }
    expand::validate(&pack, skill_dir)?;
    Ok(pack)
}

fn reject_unknown_look(text: &str) -> Result<()> {
    let table: toml::Table = toml::from_str(text)?;
    let Some(look) = table.get("look").and_then(|v| v.as_table()) else {
        return Ok(());
    };
    for key in look.keys() {
        if !matches!(
            key.as_str(),
            "preset"
                | "brightness"
                | "contrast"
                | "saturation"
                | "temperature"
                | "vignette"
                | "filter"
        ) {
            bail!("{LOOK_FILE} has unknown look field {key:?}");
        }
    }
    Ok(())
}

fn scan_fonts(skill_dir: &Path) -> Result<Vec<String>> {
    let dir = skill_dir.join("fonts");
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    for entry in read {
        let entry = entry?;
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf") {
            names.push(format!("fonts/{}", entry.file_name().to_string_lossy()));
        }
    }
    names.sort();
    Ok(names)
}

pub(super) fn contained_file(skill_dir: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    if rel.is_empty()
        || rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        bail!("{rel} escapes the skill folder");
    }
    let full = skill_dir.join(rel_path);
    let root = skill_dir
        .canonicalize()
        .unwrap_or_else(|_| skill_dir.to_path_buf());
    if let Ok(real) = full.canonicalize()
        && !real.starts_with(&root)
    {
        bail!("{rel} escapes the skill folder");
    }
    if !full.is_file() {
        bail!("{rel} is missing from the skill folder");
    }
    Ok(full)
}
