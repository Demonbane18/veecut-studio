//! Template triggers and deterministic timeline expansion.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ops::{self, Op};
use crate::project::{
    AssetKind, AssetRole, Blend, Item, ItemBody, Motion, Project, TextPreset, Track, TrackKind,
    Word,
};

use super::manifest::{LookPack, contained_file, one_usize};
use super::sound::{SoundCue, cut_times};
use super::{Workspace, set};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApplyInput {
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default)]
    pub slots: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub kind: SlotKind,
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub on_empty: OnEmpty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SlotKind {
    Images,
    Image,
    Text,
    Words,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OnEmpty {
    Skip,
    #[default]
    Reuse,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub span: Span,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundCue>,
    #[serde(default)]
    pub layers: Vec<Layer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Span {
    Seconds(f64),
    Unit(SpanUnit),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpanUnit {
    Word,
    Phrase,
    Sentence,
    ToNext,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Layer {
    #[serde(rename = "type")]
    pub kind: LayerKind,
    #[serde(default)]
    pub at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub each: Option<Each>,
    #[serde(default)]
    pub stagger: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<MotionRef>,
    #[serde(default)]
    pub blend: Blend,
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    Clip,
    Text,
    Shape,
    Adjust,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Each {
    Word,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum MotionRef {
    Named(String),
    Inline(Motion),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    pub on: On,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Words>,
    /// Minimum spoken duration for emphasis and implicit keyword matches, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_word: Option<f64>,
    pub template: String,
    #[serde(default = "one_usize")]
    pub every: usize,
    /// Rotation slot from 0, below `every`. When set, `min_gap`, `limit` and `end_before` are
    /// judged on the shared stream of matches first and then every `every`-th eligible match
    /// fires, so triggers with phases 0..every rotate templates without overlapping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<usize>,
    #[serde(default)]
    pub offset: f64,
    #[serde(default)]
    pub min_gap: f64,
    /// Minimum time between the firing (after offset) and project end, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_before: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Unit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum On {
    Start,
    End,
    Word,
    Keyword,
    Phrase,
    Sentence,
    Cut,
    Beat,
    Interval,
    Marker,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Words {
    Filter(String),
    List(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Phrase,
    Sentence,
}

#[derive(Debug, Serialize)]
pub struct PlanReport {
    pub triggers: Vec<TriggerReport>,
    pub ops: usize,
}

#[derive(Debug, Serialize)]
pub struct TriggerReport {
    pub on: On,
    pub template: String,
    pub firings: Vec<f64>,
}

const TOKENS: &[&str] = &["word", "phrase", "sentence", "n"];
static WORD_CORE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"[^\p{P}\s](?s:.*[^\p{P}\s])?").expect("valid word pattern")
});

// Parse the same syntax at load and apply. Substituted values are literal, never parsed again.
fn substitute(s: &str, mut value: impl FnMut(&str, &mut String) -> Result<()>) -> Result<String> {
    let mut rest = s;
    let mut out = String::new();
    while let Some((before, token)) = rest.split_once('{') {
        ensure!(!before.contains('}'), "unmatched '}}' in {s:?}");
        let (token, after) = token
            .split_once('}')
            .with_context(|| format!("unclosed token in {s:?}"))?;
        out.push_str(before);
        value(token, &mut out)?;
        rest = after;
    }
    ensure!(!rest.contains('}'), "unmatched '}}' in {s:?}");
    out.push_str(rest);
    Ok(out)
}

fn visit_strings(value: &mut Value, f: &mut impl FnMut(&mut String) -> Result<()>) -> Result<()> {
    match value {
        Value::String(s) => f(s)?,
        Value::Array(values) => {
            for value in values {
                visit_strings(value, f)?;
            }
        }
        Value::Object(table) => {
            for value in table.values_mut() {
                visit_strings(value, f)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn media_slot<'a>(pack: &LookPack, asset: &'a str) -> Option<&'a str> {
    let name = asset.strip_prefix('{')?.strip_suffix('}')?;
    pack.slots
        .get(name)
        .filter(|slot| matches!(slot.kind, SlotKind::Image | SlotKind::Images))?;
    Some(name)
}

fn validate_bounds(frame: Option<crate::project::Rect>) -> Result<()> {
    ensure!(
        frame.is_none_or(|f| [f.x, f.y, f.w, f.h].into_iter().all(f32::is_finite)
            && f.w > 0.0
            && f.h > 0.0),
        "frame needs finite coordinates and a positive width and height"
    );
    Ok(())
}

// Convert token-bearing fields to the same bodies used by the Editor API.
fn body(
    kind: LayerKind,
    fields: BTreeMap<String, Value>,
) -> Result<(ItemBody, Vec<crate::project::Effect>)> {
    let mut object: serde_json::Map<_, _> = fields.into_iter().collect();
    let effects = object
        .remove("effects")
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    if let Some(frame) = object.get_mut("frame")
        && let Value::Array(values) = frame
    {
        let [x, y, w, h] = values.as_slice() else {
            bail!("frame needs [x, y, width, height]")
        };
        *frame = json!({ "x": x, "y": y, "w": w, "h": h });
    }
    let name = match kind {
        LayerKind::Clip => "clip",
        LayerKind::Text => {
            let preset = object
                .get("preset")
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()?
                .unwrap_or(TextPreset::Plain);
            object
                .entry("preset")
                .or_insert(serde_json::to_value(preset)?);
            object
                .entry("anim_in")
                .or_insert(serde_json::to_value(preset.default_anim())?);
            object
                .entry("anim_out")
                .or_insert(serde_json::to_value(preset.default_anim())?);
            "text"
        }
        LayerKind::Shape => {
            if let Some(fill @ Value::String(_)) = object.get_mut("fill") {
                let color = std::mem::take(fill);
                *fill = json!({ "color": color });
            }
            "shape"
        }
        LayerKind::Adjust => "adjust",
    };
    object.insert("type".into(), Value::from(name));
    let body: ItemBody = serde_json::from_value(Value::Object(object))?;
    validate_bounds(match &body {
        ItemBody::Clip(c) => c.frame,
        ItemBody::Shape(s) => s.frame,
        ItemBody::Adjust(a) => a.frame,
        _ => None,
    })?;
    Ok((body, effects))
}

pub(super) fn validate(pack: &LookPack, dir: &Path) -> Result<()> {
    for key in pack.vars.keys().chain(pack.slots.keys()) {
        ensure!(
            !key.is_empty() && !key.contains(['{', '}']) && !TOKENS.contains(&key.as_str()),
            "reserved or invalid token {key:?}"
        );
    }
    ensure!(
        pack.vars.keys().all(|key| !pack.slots.contains_key(key)),
        "a variable and a slot have the same name"
    );
    for (name, template) in &pack.templates {
        ensure!(
            match template.span {
                Span::Seconds(s) => s.is_finite() && s > 0.0,
                _ => true,
            },
            "template {name:?} needs a positive span"
        );
        ensure!(
            !template.layers.is_empty() || template.sound.is_some(),
            "template {name:?} needs a layer or sound"
        );
        let check = |s: &str| {
            let mut dynamic = false;
            substitute(s, |token, out| {
                if let Some(value) = pack.vars.get(token) {
                    out.push_str(value);
                } else {
                    ensure!(
                        TOKENS.contains(&token) || pack.slots.contains_key(token),
                        "unknown token {{{token}}}"
                    );
                    dynamic = true;
                }
                Ok(())
            })
            .map(|s| (s, dynamic))
        };
        if let Some(track) = &template.track {
            check(track)?;
        }
        if let Some(sound) = &template.sound {
            ensure!(
                !sound.refs().is_empty(),
                "template {name:?} sound needs a ref"
            );
            ensure!(
                sound.gain_db.is_finite(),
                "template {name:?} needs a finite sound gain"
            );
            for spec in sound.refs() {
                let (resolved, dynamic) = check(spec)?;
                if !dynamic {
                    super::sound::check_sound_ref(dir, &resolved)?;
                }
            }
        }
        for layer in &template.layers {
            ensure!(
                layer.at.is_finite()
                    && layer.at >= 0.0
                    && layer.stagger.is_finite()
                    && layer.stagger >= 0.0
                    && layer
                        .end
                        .is_none_or(|end| end.is_finite() && end > layer.at),
                "template {name:?}: layer times need 0 <= at < end and nonnegative stagger"
            );
            if let Some(MotionRef::Named(motion)) = &layer.motion {
                ensure!(
                    pack.motions.contains_key(motion),
                    "template {name:?}: unknown motion {motion:?}"
                );
            }
            let keys: &[&str] = match layer.kind {
                LayerKind::Clip => &[
                    "asset",
                    "frame",
                    "radius",
                    "fit",
                    "focus",
                    "grade",
                    "opacity",
                    "src_in",
                    "speed",
                    "muted",
                    "volume",
                    "fade_in",
                    "fade_out",
                    "ken_burns",
                    "zooms",
                    "duck",
                    "transition",
                    "mask",
                ],
                LayerKind::Text => &["text", "preset", "position", "style", "anim_in", "anim_out"],
                LayerKind::Shape => &["kind", "frame", "fill", "stroke", "radius"],
                LayerKind::Adjust => &["frame"],
            };
            for key in layer.fields.keys() {
                ensure!(
                    key == "effects" || keys.contains(&key.as_str()),
                    "template {name:?}: unknown layer field {key:?}"
                );
            }
            let mut fields = layer.fields.clone();
            let mut dynamic = false;
            for value in fields.values_mut() {
                visit_strings(value, &mut |s| {
                    let (resolved, deferred) = check(s)?;
                    dynamic |= deferred;
                    *s = resolved;
                    Ok(())
                })?;
            }
            if layer.kind == LayerKind::Clip {
                let path = fields
                    .get("asset")
                    .and_then(Value::as_str)
                    .context("clip layer needs an asset string")?;
                let (_, deferred) = check(layer.fields["asset"].as_str().unwrap())?;
                if !deferred {
                    contained_file(dir, path)?;
                }
            }
            if !dynamic {
                body(layer.kind, fields).with_context(|| format!("template {name:?}"))?;
            }
        }
    }
    for (i, trigger) in pack.triggers.iter().enumerate() {
        ensure!(
            pack.templates.contains_key(&trigger.template),
            "trigger {}: unknown template {:?}",
            i + 1,
            trigger.template
        );
        ensure!(
            trigger.every != 0
                && trigger.phase.is_none_or(|phase| phase < trigger.every)
                && trigger.offset.is_finite()
                && trigger.min_gap.is_finite()
                && trigger.min_gap >= 0.0,
            "trigger {}: every must be positive, phase below every, with finite offset and nonnegative min_gap",
            i + 1
        );
        for (field, seconds) in [
            ("min_word", trigger.min_word),
            ("end_before", trigger.end_before),
        ] {
            ensure!(
                seconds.is_none_or(|s| s.is_finite() && s >= 0.0),
                "trigger {}: {field} must be finite and nonnegative",
                i + 1
            );
        }
        if trigger.on == On::Interval {
            ensure!(
                trigger.seconds.is_some_and(|s| s.is_finite() && s > 0.0),
                "interval trigger needs positive seconds"
            );
        } else {
            ensure!(
                trigger.seconds.is_none(),
                "seconds belongs to interval triggers"
            );
        }
        if let Some(Words::Filter(filter)) = &trigger.words {
            ensure!(
                matches!(
                    filter.as_str(),
                    "all" | "emphasis" | "content" | "rest" | "numbers"
                ) || pack
                    .slots
                    .get(filter)
                    .is_some_and(|s| matches!(s.kind, SlotKind::Text | SlotKind::Words)),
                "unknown words filter {filter:?}"
            );
        }
    }
    Ok(())
}

pub(super) fn uses_plain(layer: &Layer, vars: &BTreeMap<String, String>) -> bool {
    layer.kind == LayerKind::Text
        && layer
            .fields
            .get("preset")
            .and_then(Value::as_str)
            .is_none_or(|s| {
                s == "plain"
                    || s.strip_prefix('{')
                        .and_then(|s| s.strip_suffix('}'))
                        .and_then(|key| vars.get(key))
                        .is_some_and(|value| value == "plain")
            })
}

pub(super) fn fx_used(layer: &Layer, slug: &str, vars: &BTreeMap<String, String>) -> bool {
    layer
        .fields
        .get("effects")
        .and_then(Value::as_array)
        .is_some_and(|effects| {
            effects
                .iter()
                .filter_map(|effect| effect.get("fx")?.as_str())
                .any(|name| {
                    name == slug
                        || name
                            .strip_prefix('{')
                            .and_then(|s| s.strip_suffix('}'))
                            .and_then(|key| vars.get(key))
                            .is_some_and(|name| name == slug)
                })
        })
}

pub(super) fn inputs(project: &Project, pack: &LookPack, input: &ApplyInput) -> Result<ApplyInput> {
    for name in input.vars.keys() {
        ensure!(
            pack.vars.contains_key(name),
            "unknown style variable {name:?}"
        );
    }
    for name in input.slots.keys() {
        ensure!(pack.slots.contains_key(name), "unknown style slot {name:?}");
    }
    let mut vars = pack.vars.clone();
    vars.extend(input.vars.iter().map(|(k, v)| (k.clone(), v.clone())));
    let slots = pack
        .slots
        .iter()
        .map(|(name, slot)| {
            let provided = input.slots.get(name);
            let fill = || {
                let count = if slot.kind == SlotKind::Image {
                    1
                } else {
                    usize::MAX
                };
                project
                    .assets
                    .iter()
                    .filter(|a| a.kind == AssetKind::Image && !a.id.starts_with("look-asset-"))
                    .take(count)
                    .map(|a| a.id.clone())
                    .collect()
            };
            let values = match slot.kind {
                SlotKind::Image | SlotKind::Images
                    if provided.is_none()
                        || (slot.on_empty == OnEmpty::Reuse
                            && provided.is_some_and(Vec::is_empty)) =>
                {
                    fill()
                }
                _ => provided.cloned().unwrap_or_default(),
            };
            if matches!(slot.kind, SlotKind::Image | SlotKind::Text) {
                ensure!(values.len() <= 1, "slot {name:?} accepts at most one value");
            }
            Ok((name.clone(), values))
        })
        .collect::<Result<_>>()?;
    Ok(ApplyInput { vars, slots })
}

struct Spoken<'p> {
    word: &'p Word,
    start: f64,
    end: f64,
    phrase: usize,
    sentence: usize,
}

#[derive(Default)]
struct Speech<'p> {
    words: Vec<Spoken<'p>>,
    phrases: Vec<Vec<usize>>,
    sentences: Vec<Vec<usize>>,
}

impl<'p> Speech<'p> {
    fn from_project(project: &'p Project) -> Self {
        let mut speech = Self::default();
        for item in project
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Captions)
            .flat_map(|t| &t.items)
        {
            let ItemBody::Caption(caption) = &item.body else {
                continue;
            };
            let phrase = speech.phrases.len();
            speech.phrases.push(Vec::new());
            for word in &caption.words {
                let start = item.start + word.start;
                let end = (item.start + word.end).min(item.end());
                if start.is_finite() && end.is_finite() && end > start {
                    speech.words.push(Spoken {
                        word,
                        start,
                        end,
                        phrase,
                        sentence: 0,
                    });
                }
            }
        }
        // Caption tracks can overlap; use one stable timeline order even in multi-track edits.
        speech.words.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut sentence = Vec::new();
        for (i, word) in speech.words.iter_mut().enumerate() {
            speech.phrases[word.phrase].push(i);
            word.sentence = speech.sentences.len();
            sentence.push(i);
            if ends_sentence(word.word.text.trim()) {
                speech.sentences.push(std::mem::take(&mut sentence));
            }
        }
        if !sentence.is_empty() {
            speech.sentences.push(sentence);
        }
        speech
    }

    fn at(&self, t: f64) -> Option<usize> {
        let i = self
            .words
            .partition_point(|w| w.start <= t)
            .checked_sub(1)?;
        (self.words[i].end >= t).then_some(i)
    }

    fn group(&self, word: usize, unit: Unit) -> &[usize] {
        let word = &self.words[word];
        match unit {
            Unit::Phrase => &self.phrases[word.phrase],
            Unit::Sentence => &self.sentences[word.sentence],
        }
    }
}

fn ends_sentence(text: &str) -> bool {
    let text = text.trim_end_matches(['"', '”', ')']);
    if let Some(initial) = text.strip_suffix('.')
        && initial.chars().count() == 1
        && initial.starts_with(char::is_uppercase)
    {
        return false;
    }
    text.ends_with(['.', '!', '?', '…'])
}

#[derive(Clone, Copy)]
struct Event {
    at: f64,
    word: Option<usize>,
}

/// Pack expansion context contains only timeline data, including already detected beats.
pub struct Context<'a> {
    pub project: &'a Project,
    pub input: &'a ApplyInput,
    pub beats: &'a [f64],
}

#[derive(Debug)]
pub struct Planned {
    pub track: String,
    pub item: Item,
    asset: Option<AssetRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum AssetRef {
    Pack(String),
    Project(String),
}

#[derive(Debug)]
pub struct Expansion {
    pub items: Vec<Planned>,
    pub triggers: Vec<TriggerReport>,
    pub(super) cues: Vec<super::sound::TimedCue>,
}

fn normalized_word(text: &str) -> String {
    text.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// Function words and fillers that never head a card. Sorted byte-wise (apostrophe before
/// letters) for a binary search; a test checks the order.
const STOP_WORDS: &[&str] = &[
    "a", "about", "actually", "after", "all", "also", "am", "an", "and", "any", "are", "as", "at",
    "be", "because", "been", "before", "being", "between", "both", "but", "by", "can", "could",
    "did", "do", "does", "don't", "during", "each", "for", "from", "gonna", "had", "has", "have",
    "he", "her", "here", "him", "his", "how", "i", "i'm", "if", "in", "into", "is", "it", "it's",
    "its", "just", "me", "my", "of", "okay", "on", "or", "our", "over", "really", "she", "so",
    "some", "than", "that", "that's", "the", "their", "them", "then", "there", "there's", "these",
    "they", "they're", "this", "those", "through", "to", "too", "under", "until", "up", "us",
    "very", "was", "we", "we're", "well", "were", "what", "when", "where", "which", "while", "who",
    "will", "with", "would", "yeah", "you", "you're", "your",
];

fn content_word(text: &str) -> bool {
    let token = text.trim_matches(|c: char| !c.is_alphanumeric());
    // Transcripts use both ’ and '.
    let token: String = token
        .chars()
        .map(|c| {
            if c == '\u{2019}' {
                '\''
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    !token.is_empty() && STOP_WORDS.binary_search(&token.as_str()).is_err()
}

#[cfg(test)]
#[test]
fn content_words_skip_fillers_and_keep_meaning() {
    assert!(
        STOP_WORDS.windows(2).all(|w| w[0] < w[1]),
        "STOP_WORDS must stay sorted"
    );
    assert!(content_word("thermosphere,") && content_word("Storms"));
    assert!(!content_word("That's") && !content_word("that\u{2019}s") && !content_word("really"));
}

fn event_times(
    trigger: &Trigger,
    project: &Project,
    speech: &Speech<'_>,
    beats: &[f64],
    input: &ApplyInput,
    end: f64,
) -> Result<Vec<Event>> {
    ensure!(trigger.every > 0, "trigger every must be positive");
    let cutoff = end - trigger.end_before.unwrap_or(0.0);
    let on = trigger.on;
    let mut events = match on {
        On::Start | On::End => vec![Event {
            at: if on == On::Start { 0.0 } else { end },
            word: None,
        }],
        On::Word | On::Keyword => speech
            .words
            .iter()
            .enumerate()
            .map(|(i, w)| Event {
                at: w.start,
                word: Some(i),
            })
            .collect(),
        On::Phrase | On::Sentence => {
            let groups = if on == On::Phrase {
                &speech.phrases
            } else {
                &speech.sentences
            };
            groups
                .iter()
                .filter_map(|words| words.first().copied())
                .map(|i| Event {
                    at: speech.words[i].start,
                    word: Some(i),
                })
                .collect()
        }
        On::Cut => cut_times(project)
            .into_iter()
            .map(|at| Event { at, word: None })
            .collect(),
        On::Beat => beats.iter().map(|&at| Event { at, word: None }).collect(),
        On::Marker => project
            .markers
            .iter()
            .map(|m| Event {
                at: m.at,
                word: None,
            })
            .collect(),
        On::Interval => Vec::new(),
    };
    events.sort_by(|a, b| a.at.total_cmp(&b.at));

    let filter = trigger.words.as_ref();
    let words = match filter {
        Some(Words::List(words)) => words.as_slice(),
        Some(Words::Filter(name)) => input.slots.get(name).map(Vec::as_slice).unwrap_or(&[]),
        None => &[],
    };
    let list: BTreeSet<_> = words
        .iter()
        .map(|s| normalized_word(s))
        .filter(|s| !s.is_empty())
        .collect();
    let min_word = trigger.min_word.unwrap_or(0.25);
    let eligible_emphasis = |spoken: &Spoken<'_>| {
        spoken.word.emphasis
            && spoken.end - spoken.start + 1e-9 >= min_word
            && content_word(&spoken.word.text)
    };
    let passes = |word: Option<usize>| match filter {
        Some(Words::Filter(s)) if s == "all" => true,
        None if on != On::Keyword => true,
        _ => word.is_some_and(|i| {
            let spoken = &speech.words[i];
            let word = spoken.word;
            match filter {
                None => eligible_emphasis(spoken),
                Some(Words::Filter(s)) if s == "emphasis" => eligible_emphasis(spoken),
                // Any spoken word that carries meaning: no function words, long enough to read.
                Some(Words::Filter(s)) if s == "content" => {
                    spoken.end - spoken.start + 1e-9 >= min_word && content_word(&word.text)
                }
                Some(Words::Filter(s)) if s == "rest" => !word.emphasis,
                Some(Words::Filter(s)) if s == "numbers" => word.text.chars().any(char::is_numeric),
                _ => list.contains(&normalized_word(&word.text)),
            }
        }),
    };
    let mut result = Vec::<Event>::new();
    let mut limited = BTreeSet::new();
    // ponytail: hard limit pathological data-only schedules; split the style into a longer interval or lower max.
    const MAX_CANDIDATES: usize = 1_000_000;
    let step = trigger.seconds.unwrap_or(1.0);
    let mut i = 0usize;
    let mut matched = 0usize;
    let mut eligible = 0usize;
    let mut last_eligible: Option<f64> = None;
    while result.len() < trigger.max.unwrap_or(usize::MAX) {
        let mut event = if on == On::Interval {
            let at = i as f64 * step;
            if at >= end || at + trigger.offset > cutoff {
                break;
            }
            ensure!(
                i < MAX_CANDIDATES,
                "interval trigger checks more than {MAX_CANDIDATES} times; increase seconds"
            );
            Event { at, word: None }
        } else {
            let Some(&event) = events.get(i) else { break };
            event
        };
        i += 1;
        event.word = event.word.or_else(|| speech.at(event.at));
        if let Some(word) = event.word
            && let Some(unit) = match on {
                On::Phrase => Some(Unit::Phrase),
                On::Sentence => Some(Unit::Sentence),
                _ => None,
            }
            && !passes(event.word)
        {
            event.word = speech
                .group(word, unit)
                .iter()
                .copied()
                .find(|&i| passes(Some(i)));
        }
        if !passes(event.word) {
            continue;
        }
        matched += 1;
        if trigger.phase.is_none() && (matched - 1) % trigger.every != 0 {
            continue;
        }
        event.at += trigger.offset;
        let previous = if trigger.phase.is_some() {
            last_eligible
        } else {
            result.last().map(|last| last.at)
        };
        if !event.at.is_finite()
            || event.at < 0.0
            || event.at > cutoff
            || previous.is_some_and(|last| event.at - last < trigger.min_gap - 1e-9)
        {
            continue;
        }
        if let (Some(i), Some(limit)) = (event.word, trigger.limit) {
            let word = &speech.words[i];
            let group = match limit {
                Unit::Phrase => word.phrase,
                Unit::Sentence => word.sentence,
            };
            if !limited.insert(group) {
                continue;
            }
        }
        if let Some(phase) = trigger.phase {
            eligible += 1;
            last_eligible = Some(event.at);
            if (eligible - 1) % trigger.every != phase {
                continue;
            }
        }
        result.push(event);
    }
    Ok(result)
}

fn span_for(
    template: &Template,
    trigger: &Trigger,
    event: Event,
    next: f64,
    speech: &Speech<'_>,
    end: f64,
) -> (f64, f64) {
    let delta = match template.span {
        Span::Seconds(s) => s,
        Span::Unit(SpanUnit::ToNext) => next - event.at,
        Span::Unit(unit) => event
            .word
            .map(|i| {
                let word = &speech.words[i];
                let group_last = |u| {
                    speech
                        .group(i, u)
                        .iter()
                        .map(|&j| speech.words[j].end)
                        .fold(word.end, f64::max)
                };
                let last = match unit {
                    SpanUnit::Word => word.end,
                    SpanUnit::Phrase => group_last(Unit::Phrase),
                    SpanUnit::Sentence => group_last(Unit::Sentence),
                    SpanUnit::ToNext => unreachable!(),
                };
                let from = if trigger.on == On::End {
                    word.start
                } else {
                    event.at - trigger.offset
                };
                last - from
            })
            .unwrap_or_else(|| next - event.at),
    };
    if trigger.on == On::End {
        ((event.at - delta).max(0.0), event.at)
    } else {
        (event.at, (event.at + delta).min(end))
    }
}

struct Tokens<'a, 'p> {
    speech: &'a Speech<'p>,
    input: &'a ApplyInput,
    media: &'a BTreeMap<&'a str, Option<&'a str>>,
    word: Option<usize>,
    n: usize,
}

impl Tokens<'_, '_> {
    fn replace(&self, s: &str) -> Result<Option<String>> {
        let mut missing = false;
        let value = substitute(s, |token, out| {
            match token {
                "n" => {
                    use std::fmt::Write;
                    write!(out, "{}", self.n)?;
                }
                "word" => {
                    if let Some(i) = self.word {
                        let text = &self.speech.words[i].word.text;
                        if let Some(core) = WORD_CORE.find(text) {
                            out.push_str(core.as_str());
                        }
                    }
                }
                "phrase" | "sentence" => {
                    if let Some(i) = self.word {
                        let unit = if token == "phrase" {
                            Unit::Phrase
                        } else {
                            Unit::Sentence
                        };
                        for (n, &j) in self.speech.group(i, unit).iter().enumerate() {
                            if n != 0 {
                                out.push(' ');
                            }
                            out.push_str(&self.speech.words[j].word.text);
                        }
                    }
                }
                _ => {
                    if let Some(v) = self.input.vars.get(token) {
                        out.push_str(v);
                    } else if let Some(v) = self.media.get(token) {
                        if let Some(v) = v {
                            out.push_str(v);
                        } else {
                            missing = true;
                        }
                    } else if let Some(v) = self.input.slots.get(token) {
                        if v.is_empty() {
                            missing = true;
                        }
                        for (n, part) in v.iter().enumerate() {
                            if n != 0 {
                                out.push(' ');
                            }
                            out.push_str(part);
                        }
                    } else {
                        bail!("unknown token {{{token}}}");
                    }
                }
            }
            Ok(())
        })?;
        Ok((!missing).then_some(value))
    }
}

fn uses_token(value: &Value, token: &str) -> bool {
    match value {
        Value::String(s) => s.contains(token),
        Value::Array(values) => values.iter().any(|v| uses_token(v, token)),
        Value::Object(map) => map.values().any(|v| uses_token(v, token)),
        _ => false,
    }
}

pub fn expand(pack: &LookPack, cx: &Context<'_>) -> Result<Expansion> {
    let input = inputs(cx.project, pack, cx.input)?;
    expand_resolved(
        pack,
        &Context {
            input: &input,
            ..*cx
        },
    )
}

pub(super) fn expand_resolved(pack: &LookPack, cx: &Context<'_>) -> Result<Expansion> {
    let project = cx.project;
    let input = cx.input;
    let end = project.duration();
    let speech = Speech::from_project(project);
    let mut expansion = Expansion {
        items: Vec::new(),
        triggers: Vec::new(),
        cues: Vec::new(),
    };
    let mut rotation = HashMap::<&str, usize>::new();
    // Resolve only media slots mentioned by this template. All layers in a firing share a choice.
    let media: BTreeMap<_, Vec<_>> = pack
        .templates
        .iter()
        .map(|(name, template)| {
            let slots = pack
                .slots
                .iter()
                .filter(|(slot, spec)| {
                    if !matches!(spec.kind, SlotKind::Image | SlotKind::Images) {
                        return false;
                    }
                    let token = format!("{{{slot}}}");
                    template
                        .layers
                        .iter()
                        .flat_map(|l| l.fields.values())
                        .any(|v| uses_token(v, &token))
                        || template.track.as_ref().is_some_and(|s| s.contains(&token))
                        || template
                            .sound
                            .as_ref()
                            .is_some_and(|s| s.refs().iter().any(|s| s.contains(&token)))
                })
                .collect();
            (name, slots)
        })
        .collect();
    for trigger in &pack.triggers {
        let template = pack
            .templates
            .get(&trigger.template)
            .with_context(|| format!("unknown template {:?}", trigger.template))?;
        let events = event_times(trigger, project, &speech, cx.beats, input, end)?;
        expansion.triggers.push(TriggerReport {
            on: trigger.on,
            template: trigger.template.clone(),
            firings: events.iter().map(|e| e.at).collect(),
        });
        for (i, &event) in events.iter().enumerate() {
            let (start, until) = span_for(
                template,
                trigger,
                event,
                events.get(i + 1).map_or(end, |e| e.at),
                &speech,
                end,
            );
            let mut picked = BTreeMap::new();
            for &(name, slot) in &media[&trigger.template] {
                let values = input.slots.get(name).map(Vec::as_slice).unwrap_or(&[]);
                let cursor = rotation.entry(name).or_default();
                let value = match slot.kind {
                    SlotKind::Image => values.first(),
                    _ => values.get(*cursor).or_else(|| {
                        (slot.on_empty == OnEmpty::Reuse && !values.is_empty())
                            .then(|| &values[*cursor % values.len()])
                    }),
                };
                *cursor += 1;
                picked.insert(name.as_str(), value.map(String::as_str));
            }
            let tokens = Tokens {
                speech: &speech,
                input,
                media: &picked,
                word: event.word,
                n: i + 1,
            };
            if let Some(sound) = &template.sound
                && let Some(reference) = sound.refs().get(i % sound.refs().len().max(1))
                && let Some(spec) = tokens.replace(reference)?
            {
                expansion.cues.push(super::sound::TimedCue {
                    at: event.at,
                    spec,
                    gain_db: sound.gain_db,
                });
            }
            let Some(track) = tokens.replace(template.track.as_deref().unwrap_or("Style"))? else {
                continue;
            };
            for (li, layer) in template.layers.iter().enumerate() {
                let plan_layer = |out: &mut Vec<Planned>,
                                  word,
                                  anchor: f64,
                                  stagger: f64,
                                  default_end: f64|
                 -> Result<()> {
                    let raw_start = anchor + layer.at + stagger;
                    let start = raw_start.clamp(0.0, end);
                    let stop = layer
                        .end
                        .map_or(default_end, |relative| anchor + relative + stagger)
                        .min(until);
                    if stop - start <= 1e-9 {
                        return Ok(());
                    }
                    let tokens = Tokens { word, ..tokens };
                    let mut fields = layer.fields.clone();
                    let mut missing = false;
                    for value in fields.values_mut() {
                        visit_strings(value, &mut |s| {
                            if !s.contains(['{', '}']) {
                                return Ok(());
                            }
                            if let Some(replaced) = tokens.replace(s)? {
                                *s = replaced;
                            } else {
                                missing = true;
                            }
                            Ok(())
                        })?;
                    }
                    if missing {
                        return Ok(());
                    }
                    let asset = if layer.kind == LayerKind::Clip {
                        let raw = layer
                            .fields
                            .get("asset")
                            .and_then(Value::as_str)
                            .context("clip layer needs an asset string")?;
                        let value = fields["asset"]
                            .as_str()
                            .context("clip layer needs an asset string")?
                            .to_owned();
                        Some(if media_slot(pack, raw).is_some() {
                            AssetRef::Project(value)
                        } else {
                            AssetRef::Pack(value)
                        })
                    } else {
                        None
                    };
                    let (body, effects) = body(layer.kind, fields)?;
                    if let ItemBody::Text(text) = &body
                        && text.text.trim().is_empty()
                    {
                        return Ok(());
                    }
                    let mut item = Item::new("", start, stop - start, body);
                    item.motion = layer.motion.as_ref().map(|motion| match motion {
                        MotionRef::Inline(motion) => motion.clone(),
                        MotionRef::Named(name) => pack.motions[name].clone(),
                    });
                    // End-relative keys can cross intro keys when clipped by the timeline.
                    // Resolve and order keys by actual item length; duplicate times keep the later key.
                    if let Some(motion) = &mut item.motion {
                        motion.keys.sort_by(|a, b| {
                            a.time(item.duration).total_cmp(&b.time(item.duration))
                        });
                        motion.keys.reverse();
                        motion
                            .keys
                            .dedup_by(|a, b| a.time(item.duration) == b.time(item.duration));
                        motion.keys.reverse();
                    }
                    item.effects = effects;
                    item.blend = layer.blend;
                    out.push(Planned {
                        track: track.clone(),
                        item,
                        asset,
                    });
                    Ok(())
                };
                let apply = |out: &mut Vec<Planned>, word, anchor, stagger, stop| {
                    plan_layer(out, word, anchor, stagger, stop).with_context(|| {
                        format!(
                            "template {:?}, firing {}, layer {}",
                            trigger.template,
                            i + 1,
                            li + 1
                        )
                    })
                };
                if layer.each == Some(Each::Word) {
                    let first = speech
                        .words
                        .partition_point(|w| w.start < start - trigger.offset - 1e-9);
                    for (wi, word) in speech
                        .words
                        .iter()
                        .enumerate()
                        .skip(first)
                        .take_while(|(_, w)| w.start + trigger.offset < until)
                    {
                        let delay = (wi - first) as f64 * layer.stagger;
                        let next = speech.words.get(wi + 1).map_or(until, |w| {
                            w.start + trigger.offset + layer.at + delay + layer.stagger
                        });
                        apply(
                            &mut expansion.items,
                            Some(wi),
                            word.start + trigger.offset,
                            delay,
                            next,
                        )?;
                    }
                } else {
                    apply(
                        &mut expansion.items,
                        event.word,
                        start,
                        i as f64 * layer.stagger,
                        until,
                    )?;
                }
            }
        }
    }
    let occupied: BTreeSet<_> = project
        .assets
        .iter()
        .map(|a| a.id.as_str())
        .chain(project.tracks.iter().map(|t| t.id.as_str()))
        .filter(|id| id.starts_with("look-layer-"))
        .collect();
    let mut serial = 0;
    for layer in &mut expansion.items {
        loop {
            serial += 1;
            let id = format!("look-layer-{serial}");
            if !occupied.contains(id.as_str()) {
                layer.item.id = id;
                break;
            }
        }
    }
    Ok(expansion)
}

pub(super) fn music_beats(project: &Project, project_dir: &Path) -> Result<Vec<f64>> {
    const RATE: u32 = 22_050;
    let mut analysis: HashMap<&str, Vec<f64>> = HashMap::new();
    let mut times = Vec::new();
    for item in project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Audio && !t.muted)
        .flat_map(|t| &t.items)
    {
        let Some(clip) = item.clip().filter(|c| !c.muted) else {
            continue;
        };
        let Some(asset) = project
            .asset(&clip.asset)
            .filter(|a| a.role == AssetRole::Music)
        else {
            continue;
        };
        if !analysis.contains_key(asset.id.as_str()) {
            let pcm = crate::media::pcm_mono(&project.asset_path(project_dir, asset), RATE, None)?;
            analysis.insert(&asset.id, crate::analyze::beats(&pcm, RATE).beats);
        }
        let stop = clip.src_out(item.duration);
        times.extend(
            analysis[asset.id.as_str()]
                .iter()
                .copied()
                .filter(|&t| t >= clip.src_in && t < stop)
                .map(|t| item.start + (t - clip.src_in) / clip.speed),
        );
    }
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    Ok(times)
}

pub(super) fn ensure_track(
    scratch: &mut Project,
    ops: &mut Vec<Op>,
    kind: TrackKind,
    name: &str,
) -> Result<String> {
    if let Some(track) = scratch
        .tracks
        .iter()
        .find(|t| t.kind == kind && (t.name == name || t.id == name))
    {
        return Ok(track.id.clone());
    }
    if kind == TrackKind::Overlay
        && !name.is_empty()
        && !name.starts_with("look-")
        && scratch.track(name).is_none()
        && scratch.asset(name).is_none()
        && scratch.item(name).is_none()
    {
        let track = Track {
            id: name.into(),
            kind,
            name: name.into(),
            muted: false,
            hidden: false,
            locked: false,
            items: Vec::new(),
        };
        let op = set("/tracks/-", &track)?;
        ops::apply(scratch, &op)?;
        ops.push(op);
        return Ok(track.id);
    }
    let op = Op::AddTrack {
        kind,
        name: Some(name.into()),
    };
    let id = ops::apply(scratch, &op)?.items.remove(0);
    ops.push(op);
    Ok(id)
}

pub(super) fn materialize(
    ws: &Workspace,
    scratch: &mut Project,
    project_dir: &Path,
    skill_dir: &Path,
    planned: Vec<Planned>,
    ops: &mut Vec<Op>,
) -> Result<()> {
    let mut imported = HashMap::<AssetRef, String>::new();
    let mut additions = Vec::with_capacity(planned.len());
    let before_sources = scratch.sources.len();
    let before_assets = scratch.assets.len();
    let mut tracks = HashMap::<String, String>::new();
    for mut layer in planned {
        if let Some(asset_ref) = layer.asset {
            let ItemBody::Clip(clip) = &mut layer.item.body else {
                unreachable!()
            };
            let id = if let Some(id) = imported.get(&asset_ref) {
                id.clone()
            } else {
                let (path, role) = match &asset_ref {
                    AssetRef::Pack(rel) => (contained_file(skill_dir, rel)?, AssetRole::Broll),
                    AssetRef::Project(rel) => (project_dir.join(rel), AssetRole::Image),
                };
                let before = scratch.assets.len();
                let mut id = match &asset_ref {
                    AssetRef::Project(id) if scratch.asset(id).is_some() => id.clone(),
                    _ => super::sound::asset_for_file(ws, scratch, project_dir, &path, role)?,
                };
                if role == AssetRole::Broll && scratch.assets.len() != before {
                    let owned_id = scratch.new_id("look-asset");
                    scratch.assets[before].id.clone_from(&owned_id);
                    if let Some(source) = scratch.sources.remove(&id) {
                        scratch.sources.insert(owned_id.clone(), source);
                    }
                    id = owned_id;
                }
                let asset = scratch
                    .asset(&id)
                    .context("look asset import did not return an asset")?;
                ensure!(
                    asset.kind != AssetKind::Audio
                        && (role != AssetRole::Image || asset.kind == AssetKind::Image),
                    "look clip expects {}: {}",
                    if role == AssetRole::Image {
                        "an image"
                    } else {
                        "a picture"
                    },
                    path.display()
                );
                imported.insert(asset_ref, id.clone());
                id
            };
            clip.asset = id;
            let asset = scratch.asset(&clip.asset).unwrap();
            if asset.kind == AssetKind::Video && asset.duration > 0.0 && clip.speed > 0.0 {
                layer.item.duration = layer
                    .item
                    .duration
                    .min((asset.duration - clip.src_in) / clip.speed);
                if layer.item.duration <= 0.0 {
                    continue;
                }
                if let Some(motion) = &mut layer.item.motion {
                    let duration = layer.item.duration;
                    motion
                        .keys
                        .sort_by(|a, b| a.time(duration).total_cmp(&b.time(duration)));
                    motion
                        .keys
                        .dedup_by(|a, b| a.time(duration) == b.time(duration));
                }
            }
        }
        let track = if let Some(id) = tracks.get(&layer.track) {
            id.clone()
        } else {
            let id = ensure_track(scratch, ops, TrackKind::Overlay, &layer.track)?;
            tracks.insert(layer.track, id.clone());
            id
        };
        additions.push(Op::AddItem {
            track,
            item: layer.item,
        });
    }
    if scratch.assets.len() != before_assets {
        ops.push(set("/assets", &scratch.assets)?);
    }
    if scratch.sources.len() != before_sources {
        ops.push(set("/sources", &scratch.sources)?);
    }
    ops.extend(additions);
    Ok(())
}
