//! Look packs (`veecut.toml`, schemas 1 and 2) compile to one Editor API batch.
//!
//! Text overrides patch every existing text item of that preset. They are not stored on the
//! project, so a text item added later keeps the preset default until the look is applied again.
//!
//! Clip grade, motion and fit hit image clips, B-roll or source videos on overlay tracks,
//! explainer main-track clips, and documentary main-track videos that are not the speaker. The
//! speaker is a main-track video on a talking-head or documentary project whose asset has a
//! transcript (`transcript.json` or `transcript-<asset>.json`).
//!
//! `transitions.every` (default 1) marks main-track cuts whose 1-based item index is divisible
//! by `every`. Motion capture is Hold, Push or Glide, not the original Ken Burns path.
//! Look-added overlays and audio use reserved `look-` item IDs and replace the previous look's
//! items on reapply. Capture keeps these overlays; ordinary story text stays in the project.
//!
//! Timings and sizes follow published measurements in Jad M.H's (NextPhase AI) Arcade Motion
//! Graphics / Motion Graphics V3 skills; code written fresh.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};

use crate::ops::{self, Op};
use crate::project::{
    Anim, AppliedStyle, Asset, AssetKind, AssetRole, Canvas, Caption, Clip, Effect, Fx, Item,
    ItemBody, KenBurns, LoopAnim, Point, Project, Text, TextPreset, TextStyle, Track, TrackKind,
    Transition, VideoKind, Word,
};
use crate::recipes::ExplainerMotion;
#[cfg(test)]
use crate::sfx;
use crate::transcript::Transcript;
use crate::workspace::Workspace;

mod expand;
mod manifest;
mod mix;
mod sound;

pub use expand::{
    ApplyInput, Context as ExpansionContext, Each, Expansion, Layer, LayerKind, MotionRef, On,
    OnEmpty, PlanReport, Planned, Slot, SlotKind, Span, SpanUnit, Template, Trigger, TriggerReport,
    Unit, Words, expand,
};
pub(crate) use manifest::load_for_check;
pub use manifest::{
    CAPS, CaptionPatch, ClipLook, LOOK_FILE, LookPack, Manifest, OverlayLook, SoundLook,
    TransitionLook, load, manifest,
};
pub use mix::MixCapture;
pub use sound::{Refs as SoundRefs, SoundCue};

use sound::sound_ops;
pub(crate) use sound::voice_level;

/// Independently applicable style sections, in the order used by `LookPack::sections`.
pub const SECTION_NAMES: [&str; 9] = [
    "canvas",
    "look",
    "captions",
    "text",
    "clips",
    "transitions",
    "overlays",
    "music",
    "sfx",
];

/// How strong [`Fx::SmoothSkin`] is on `item`, 0 to 1. None without it.
pub fn skin(item: &Item) -> Option<f32> {
    let skin = item.effects.iter().find(|e| e.fx == Fx::SmoothSkin);
    skin.map(|effect| effect.amount)
}

/// The change that sets it to `amount`, or takes it off at 0. Empty when it is like that already.
pub fn set_skin(item: &Item, amount: f32) -> Vec<Op> {
    if skin(item).unwrap_or(0.0) == amount {
        return Vec::new();
    }
    let mut effects = item.effects.clone();
    smooth_skin(&mut effects, amount);
    vec![Op::Patch {
        item: item.id.clone(),
        patch: json!({ "effects": effects }),
    }]
}

/// [`set_skin`] for the effects of an item somebody is editing.
pub fn smooth_skin(effects: &mut Vec<Effect>, amount: f32) {
    effects.retain(|e| e.fx != Fx::SmoothSkin);
    if amount > 0.0 {
        // Before the others, so film grain stays grain.
        effects.insert(
            0,
            Effect {
                fx: Fx::SmoothSkin,
                amount: amount.min(1.0),
                size: 0.0,
                speed: 0.0,
                color: None,
                seed: 0,
            },
        );
    }
}

/// Editor API ops with default pack inputs. Does not change `project`.
pub fn ops_for(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    pack: &LookPack,
) -> Result<Vec<Op>> {
    ops_for_with_input(
        ws,
        project,
        project_dir,
        skill_dir,
        pack,
        &ApplyInput::default(),
    )
}

pub fn ops_for_with_input(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    pack: &LookPack,
    input: &ApplyInput,
) -> Result<Vec<Op>> {
    Ok(plan(
        ws,
        project,
        project_dir,
        skill_dir,
        pack,
        input,
        Target::Whole,
    )?
    .0)
}

pub fn plan_report(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    input: &ApplyInput,
) -> Result<PlanReport> {
    let (ops, report) = plan(
        ws,
        project,
        project_dir,
        skill_dir,
        &load(skill_dir)?,
        input,
        Target::Whole,
    )?;
    ops::apply_all(&mut project.clone(), &ops)?;
    Ok(report)
}

/// Apply one declared section and its dependencies without replacing the base style.
/// Generated overlays, music and cues replace only the selected section's earlier items.
pub fn section_plan(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    section: &str,
) -> Result<Vec<Op>> {
    section_ops_for(
        ws,
        project,
        project_dir,
        skill_dir,
        &load(skill_dir)?,
        section,
    )
}

/// Like `ops_for`, but for one part of a pack the editor has already checked.
pub fn section_ops_for(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    pack: &LookPack,
    section: &str,
) -> Result<Vec<Op>> {
    Ok(plan(
        ws,
        project,
        project_dir,
        skill_dir,
        pack,
        &ApplyInput::default(),
        Target::Section(section),
    )?
    .0)
}

/// The `/fonts` set that adds the pack's font files to the project, when any are new.
fn font_op(project: &Project, skill_dir: &Path, pack: &LookPack) -> Result<Option<Op>> {
    let mut fonts = project.fonts.clone();
    for rel in &pack.fonts {
        let path = skill_dir.join(rel).to_string_lossy().to_string();
        if !fonts.iter().any(|have| have == &path) {
            fonts.push(path);
        }
    }
    Ok(if fonts == project.fonts {
        None
    } else {
        Some(set("/fonts", &fonts)?)
    })
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Whole,
    Section(&'a str),
    Thumbnail(Option<&'a str>),
}

/// Draw the same layers as applying the card or selected part, without hashing
/// skill folders each time the user scrubs to a different frame.
pub fn thumbnail_project(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    pack: &LookPack,
    only: Option<&str>,
) -> Result<Project> {
    let (ops, _) = plan(
        ws,
        project,
        project_dir,
        skill_dir,
        pack,
        &ApplyInput::default(),
        Target::Thumbnail(only),
    )?;
    let mut preview = project.clone();
    ops::apply_all(&mut preview, &ops)?;
    Ok(preview)
}

/// A look on a drawn picture with a title and a caption, `size` pixels large: to show what it
/// does where there is no edit to show it on.
pub fn sample(
    ws: &Workspace,
    skill_dir: &Path,
    pack: &LookPack,
    size: (u32, u32),
) -> Result<tiny_skia::Pixmap> {
    let dir = tempfile::tempdir()?;
    let picture = dir.path().join("person.png");
    crate::render::person(size).save_png(&picture)?;
    let canvas = Canvas::new(size.0 * 4, size.1 * 4);
    let mut project = Project::new("Sample", VideoKind::Explainer, canvas);
    project.assets.push(Asset {
        id: "person".into(),
        path: picture,
        kind: AssetKind::Image,
        role: AssetRole::Image,
        duration: 0.0,
        width: size.0,
        height: size.1,
        fps: 0.0,
        has_audio: false,
    });
    let mut add = |kind, id: &str, body| {
        let mut tracks = project.tracks.iter_mut();
        let track = tracks.find(|track| track.kind == kind);
        let track = track.expect("a standard track");
        track.items.push(Item::new(id, 0.0, 4.0, body));
    };
    let clip = Clip::new("person", 0.0);
    add(TrackKind::Main, "clip-1", ItemBody::Clip(clip));
    let hook = Text {
        text: "Wait for it".into(),
        preset: TextPreset::Hook,
        style: TextStyle::default(),
        position: None,
        anim_in: Anim::default(),
        anim_out: Anim::default(),
        anim_loop: LoopAnim::default(),
        anim_secs: None,
    };
    add(TrackKind::Text, "text-1", ItemBody::Text(hook));
    let words = ["This", "is", "your", "video"].into_iter().enumerate();
    let words = words.map(|(index, text)| Word {
        text: text.into(),
        start: index as f64 * 0.4,
        end: (index + 1) as f64 * 0.4,
        emphasis: index == 2,
    });
    let caption = Caption {
        words: words.collect(),
    };
    add(TrackKind::Captions, "cap-1", ItemBody::Caption(caption));
    let project = thumbnail_project(ws, &project, dir.path(), skill_dir, pack, None)?;
    crate::render::render_frame(&project, dir.path(), 1.1, size.0, size.1)
}

fn plan(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    pack: &LookPack,
    input: &ApplyInput,
    target: Target<'_>,
) -> Result<(Vec<Op>, PlanReport)> {
    let only = match target {
        Target::Section(section) => Some(section),
        Target::Whole => None,
        Target::Thumbnail(only) => only,
    };
    if let Some(section) = only {
        let sections = pack.sections();
        ensure!(
            sections.contains(&section),
            "this style has no {section} section; available sections: {}",
            if sections.is_empty() {
                "(none)".into()
            } else {
                sections.join(", ")
            }
        );
    }
    let skill_dir = std::path::absolute(skill_dir)
        .with_context(|| format!("resolving {}", skill_dir.display()))?;
    // A saved mix is one batch, not a full replacement followed by several partial applies.
    let scope = (pack.parts_only && only.is_none()).then(|| pack.sections());
    let selected = |section| {
        only.is_none_or(|only| only == section)
            && scope.as_ref().is_none_or(|parts| parts.contains(&section))
    };
    let mut ops = Vec::new();
    let mut clean = project.clone();
    for (index, track) in clean.tracks.iter_mut().enumerate() {
        let before = track.items.len();
        track.items.retain(|item| {
            let Some(section) = generated_section(project, item) else {
                return true;
            };
            !(selected(section)
                || (!pack.parts_only && only == Some("sfx") && item.id.starts_with("look-cue-")))
        });
        if track.items.len() != before {
            ops.push(set(&format!("/tracks/{index}/items"), &track.items)?);
        }
    }
    // A declared clip, text or transition rule may have no targets in this edit.
    // Only credit a part when the rule actually planned an operation.
    let mut touched = Vec::new();
    for section in ["captions", "look", "canvas", "text", "clips", "transitions"] {
        if !selected(section) {
            continue;
        }
        let before = ops.len();
        match section {
            "captions" => {
                if let Some(captions) = &pack.captions {
                    caption_ops(captions, &mut ops)?;
                }
            }
            "look" => {
                if let Some(look) = &pack.look {
                    ops.push(set("/look", look)?);
                }
            }
            "canvas" => canvas_ops(pack, &mut ops)?,
            "text" => text_ops(&clean, pack, &mut ops)?,
            "clips" => clip_ops(&clean, project_dir, pack, &mut ops)?,
            "transitions" => transition_ops(&clean, pack, &mut ops),
            _ => unreachable!(),
        }
        if ops.len() > before {
            touched.push(section);
        }
    }
    if selected("captions") || selected("text") || selected("overlays") {
        ops.extend(font_op(&clean, &skill_dir, pack)?);
    }
    let input = if selected("overlays") {
        expand::inputs(&clean, pack, input)?
    } else {
        ApplyInput::default()
    };
    let mut decorated = clean;
    ops::apply_all(&mut decorated, &ops)?;
    if selected("overlays") {
        overlay_ops(&mut decorated, pack, &mut ops)?;
    }
    if selected("music") || selected("sfx") {
        let audio = sound_ops(ws, &decorated, project_dir, &skill_dir, pack, only)?;
        ops::apply_all(&mut decorated, &audio)?;
        ops.extend(audio);
    }
    let mut triggers = Vec::new();
    if selected("overlays") && !pack.triggers.is_empty() {
        let beats = if pack.triggers.iter().any(|t| t.on == On::Beat) {
            expand::music_beats(&decorated, project_dir)?
        } else {
            Vec::new()
        };
        let planned = expand::expand_resolved(
            pack,
            &ExpansionContext {
                project: &decorated,
                input: &input,
                beats: &beats,
            },
        )?;
        triggers = planned.triggers;
        expand::materialize(
            ws,
            &mut decorated,
            project_dir,
            &skill_dir,
            planned.items,
            &mut ops,
        )?;
        sound::cue_ops(
            ws,
            &mut decorated,
            project_dir,
            &skill_dir,
            planned.cues,
            &mut ops,
        )?;
    }
    if !matches!(target, Target::Thumbnail(_)) {
        let mut parts = project.style_parts.clone();
        // Generated sections replace their predecessors even when the new pack
        // provides no replacement. Hand-placed items never count as pack content.
        for section in ["music", "sfx", "overlays"] {
            if selected(section) {
                parts.remove(section);
                // Trigger layers and their cues are deferred AddItem ops. Sound
                // beds and cut effects, in contrast, are already on the scratch tracks.
                let generated = if section == "overlays" {
                    ops.iter().any(|op| matches!(op, Op::AddItem { .. }))
                } else {
                    decorated
                        .tracks
                        .iter()
                        .flat_map(|t| &t.items)
                        .any(|item| generated_section(&decorated, item) == Some(section))
                };
                if generated {
                    touched.push(section);
                }
            }
        }
        if !touched.is_empty() {
            let source = crate::skills::applied_source(ws, &skill_dir)?;
            for section in touched {
                if let Some(source) = &source {
                    parts.insert(section.to_owned(), source.clone());
                } else {
                    parts.remove(section);
                }
            }
        }
        if parts != project.style_parts {
            ops.push(set("/style_parts", &parts)?);
        }
    }
    if matches!(target, Target::Whole) && !pack.parts_only {
        let name = skill_dir
            .file_name()
            .context("style needs a named folder")?;
        ops.push(set(
            "/style",
            &AppliedStyle {
                name: name.to_string_lossy().into_owned(),
                vars: input.vars,
                slots: input.slots,
            },
        )?);
    }
    let report = PlanReport {
        triggers,
        ops: ops.len(),
    };
    Ok((ops, report))
}

fn generated_section(project: &Project, item: &Item) -> Option<&'static str> {
    if !item.id.starts_with("look-") {
        return None;
    }
    if item.id.starts_with("look-cue-") {
        return Some("overlays");
    }
    if item.id.starts_with("look-music-") {
        return Some("music");
    }
    if item.id.starts_with("look-sfx-") {
        return Some("sfx");
    }
    // Older full applies used look-sound IDs for both music and cues.
    Some(
        match item.clip().and_then(|clip| project.asset(&clip.asset)) {
            Some(asset) if asset.kind == AssetKind::Audio && asset.role == AssetRole::Music => {
                "music"
            }
            Some(asset) if asset.kind == AssetKind::Audio => "sfx",
            _ => "overlays",
        },
    )
}

fn canvas_ops(pack: &LookPack, ops: &mut Vec<Op>) -> Result<()> {
    if let Some(color) = pack.background {
        ops.push(set("/canvas/background", &color)?);
    }
    if let Some(aspect) = &pack.aspect {
        let canvas = Canvas::from_aspect(aspect)
            .with_context(|| format!("aspect {aspect:?} must be 9:16, 16:9, 4:5 or 1:1"))?;
        ops.push(set("/canvas/width", &canvas.width)?);
        ops.push(set("/canvas/height", &canvas.height)?);
    }
    Ok(())
}

fn text_ops(project: &Project, pack: &LookPack, ops: &mut Vec<Op>) -> Result<()> {
    for (preset, style) in &pack.text {
        if *style == TextStyle::default() {
            continue;
        }
        for track in &project.tracks {
            for item in &track.items {
                if let ItemBody::Text(text) = &item.body
                    && text.preset == *preset
                {
                    ops.push(Op::Patch {
                        item: item.id.clone(),
                        patch: json!({ "style": style }),
                    });
                }
            }
        }
    }
    Ok(())
}

fn clip_ops(
    project: &Project,
    project_dir: &Path,
    pack: &LookPack,
    ops: &mut Vec<Op>,
) -> Result<()> {
    if let Some(clips) = &pack.clips {
        let patch = clip_patch(clips)?;
        let mut still_index = 0;
        for track in &project.tracks {
            for item in &track.items {
                let Some(clip) = item.clip() else { continue };
                if !takes_clip_look(project, project_dir, track, clip) {
                    continue;
                }
                let mut patch = patch.clone();
                if !clips.still_motions.is_empty()
                    && project
                        .asset(&clip.asset)
                        .is_some_and(|a| a.kind == AssetKind::Image)
                {
                    let motion = clips.still_motions[still_index % clips.still_motions.len()];
                    patch.insert("ken_burns".into(), serde_json::to_value(burns_for(motion))?);
                    still_index += 1;
                }
                if !patch.is_empty() {
                    ops.push(Op::Patch {
                        item: item.id.clone(),
                        patch: Value::Object(patch),
                    });
                }
            }
        }
    }
    Ok(())
}

fn transition_ops(project: &Project, pack: &LookPack, ops: &mut Vec<Op>) {
    if let Some(tr) = &pack.transitions {
        let (kind, duration) = (tr.kind, tr.duration);
        let wanted = Transition { kind, duration };
        let mut project = project.clone();
        project.normalize();
        ops.extend(ops::each_cut(&project, tr.every, &wanted).ops);
    }
}

fn overlay_ops(project: &mut Project, pack: &LookPack, ops: &mut Vec<Op>) -> Result<()> {
    let end = project.duration();
    for overlay in &pack.overlays {
        let until = overlay.end.unwrap_or(end).min(end);
        if until <= overlay.start {
            continue;
        }
        let mut style =
            serde_json::to_value(pack.text.get(&overlay.preset).cloned().unwrap_or_default())?;
        if let Value::Object(overrides) = serde_json::to_value(&overlay.style)? {
            style
                .as_object_mut()
                .expect("text style is an object")
                .extend(overrides);
        }
        let track = project
            .track_of_kind(TrackKind::Text)
            .map(|i| project.tracks[i].id.clone())
            .map_or_else(
                || expand::ensure_track(project, ops, TrackKind::Text, "Text"),
                Ok,
            )?;
        let item = Item::new(
            project.new_id("look-overlay"),
            overlay.start,
            until - overlay.start,
            ItemBody::Text(Text {
                text: overlay.text.clone(),
                preset: overlay.preset,
                position: overlay.position,
                style: serde_json::from_value(style)?,
                anim_in: overlay.anim_in.unwrap_or(overlay.preset.default_anim()),
                anim_out: overlay.anim_out.unwrap_or(overlay.preset.default_anim()),
                ..Default::default()
            }),
        );
        let add = Op::AddItem { track, item };
        ops::apply(project, &add)?;
        ops.push(add);
    }
    Ok(())
}

/// Loads the pack, plans ops, and applies them atomically. Returns the op count.
pub fn apply(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    skill_dir: &Path,
    input: &ApplyInput,
) -> Result<usize> {
    let pack = load(skill_dir)?;
    let ops = ops_for_with_input(ws, project, project_dir, skill_dir, &pack, input)?;
    let n = ops.len();
    ops::apply_all(project, &ops)?;
    Ok(n)
}

/// The project's look, reversed into a pack that declares the capabilities it uses. No font or
/// sound refs (those files may not live in a skill folder). Motion is the nearest Hold / Push /
/// Glide, taken from the first visual clip.
pub fn capture(project: &Project) -> LookPack {
    let mut pack = capture_visual(project, Path::new(""), false);
    pack.declare_capabilities();
    pack
}

fn capture_visual(project: &Project, dir: &Path, parts_only: bool) -> LookPack {
    let mut text = BTreeMap::new();
    for track in &project.tracks {
        for item in &track.items {
            if let ItemBody::Text(body) = &item.body
                && body.style != TextStyle::default()
            {
                text.entry(body.preset)
                    .or_insert_with(|| body.style.clone());
            }
        }
    }
    let visual = project.tracks.iter().find_map(|track| {
        track.items.iter().find_map(|item| {
            let clip = item.clip()?;
            takes_clip_look(project, dir, track, clip).then_some(clip)
        })
    });
    let duration = project.duration();
    // A LUT is a file of this project, so a style that named it would fail everywhere else.
    let mut look = project.look.clone();
    look.filter = look.filter.filter(|filter| filter.lut().is_none());
    // Mixes can explicitly include fixed overlay words, never expanded transcript triggers.
    let overlay_prefix = if parts_only { "look-overlay-" } else { "look-" };
    LookPack {
        schema: 2,
        parts_only,
        kinds: Vec::new(),
        aspect: None,
        captions: Some(caption_patch(&project.captions)),
        look: Some(look),
        background: Some(project.canvas.background),
        text,
        overlays: project
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter_map(|item| {
                let ItemBody::Text(body) = &item.body else {
                    return None;
                };
                item.id.starts_with(overlay_prefix).then(|| OverlayLook {
                    preset: body.preset,
                    text: body.text.clone(),
                    position: body.position,
                    style: body.style.clone(),
                    start: item.start,
                    end: (item.end() < duration - 0.001).then_some(item.end()),
                    anim_in: Some(body.anim_in),
                    anim_out: Some(body.anim_out),
                })
            })
            .collect(),
        clips: visual.map(|clip| ClipLook {
            grade: clip.grade.clone(),
            motion: Some(motion_of(clip)),
            fit: Some(clip.fit),
            still_motions: Vec::new(),
        }),
        transitions: capture_transition(project),
        ..LookPack::default()
    }
}

fn caption_patch(style: &crate::project::CaptionStyle) -> CaptionPatch {
    CaptionPatch {
        mode: Some(style.mode),
        font: Some(style.font.clone()),
        size: Some(style.size),
        color: Some(style.color),
        highlight: Some(style.highlight),
        stroke: Some(style.stroke),
        shadow: Some(style.shadow),
        boxed: Some(style.boxed),
        ink_on_light: Some(style.ink_on_light),
        uppercase: Some(style.uppercase),
        position: Some(style.position),
        max_words: Some(style.max_words),
        max_chars: Some(style.max_chars),
    }
}

fn caption_ops(patch: &CaptionPatch, ops: &mut Vec<Op>) -> Result<()> {
    let mut push = |field: &str, value: Option<Value>| -> Result<()> {
        if let Some(value) = value {
            ops.push(Op::Set {
                path: format!("/captions/{field}"),
                value,
            });
        }
        Ok(())
    };
    push("mode", patch.mode.map(|v| json!(v)))?;
    push("font", patch.font.as_ref().map(|v| json!(v)))?;
    push("size", patch.size.map(|v| json!(v)))?;
    push("color", patch.color.map(|v| json!(v)))?;
    push("highlight", patch.highlight.map(|v| json!(v)))?;
    push("stroke", patch.stroke.map(|v| json!(v)))?;
    push("shadow", patch.shadow.map(|v| json!(v)))?;
    push("boxed", patch.boxed.map(|v| json!(v)))?;
    push("ink_on_light", patch.ink_on_light.map(|v| json!(v)))?;
    push("uppercase", patch.uppercase.map(|v| json!(v)))?;
    push("position", patch.position.map(|v| json!(v)))?;
    push("max_words", patch.max_words.map(|v| json!(v)))?;
    push("max_chars", patch.max_chars.map(|v| json!(v)))?;
    Ok(())
}

fn clip_patch(clips: &ClipLook) -> Result<serde_json::Map<String, Value>> {
    let mut patch = serde_json::Map::new();
    if let Some(grade) = &clips.grade {
        patch.insert("grade".into(), serde_json::to_value(grade)?);
    }
    if let Some(fit) = clips.fit {
        patch.insert("fit".into(), serde_json::to_value(fit)?);
    }
    if let Some(motion) = clips.motion {
        patch.insert("ken_burns".into(), serde_json::to_value(burns_for(motion))?);
    }
    Ok(patch)
}

fn set(path: &str, value: &impl Serialize) -> Result<Op> {
    Ok(Op::Set {
        path: path.into(),
        value: serde_json::to_value(value)?,
    })
}

fn takes_clip_look(project: &Project, project_dir: &Path, track: &Track, clip: &Clip) -> bool {
    let Some(asset) = project.asset(&clip.asset) else {
        return false;
    };
    if speaker_clip(project, project_dir, track, asset) {
        return false;
    }
    if asset.kind == AssetKind::Image || matches!(asset.role, AssetRole::Image | AssetRole::Logo) {
        return track.kind.is_visual();
    }
    if asset.kind != AssetKind::Video {
        return false;
    }
    let role_ok = matches!(asset.role, AssetRole::Broll | AssetRole::Source);
    if track.kind == TrackKind::Overlay && role_ok {
        return true;
    }
    if project.kind == VideoKind::Explainer && track.kind == TrackKind::Main {
        return true;
    }
    project.kind == VideoKind::Documentary && track.kind == TrackKind::Main && role_ok
}

fn speaker_clip(project: &Project, project_dir: &Path, track: &Track, asset: &Asset) -> bool {
    matches!(
        project.kind,
        VideoKind::TalkingHeadShort | VideoKind::TalkingHeadLong | VideoKind::Documentary
    ) && track.kind == TrackKind::Main
        && asset.kind == AssetKind::Video
        && has_transcript(project_dir, &asset.id)
}

fn has_transcript(project_dir: &Path, asset_id: &str) -> bool {
    if project_dir
        .join(format!("transcript-{asset_id}.json"))
        .is_file()
    {
        return true;
    }
    Transcript::load(&project_dir.join("transcript.json"))
        .ok()
        .is_some_and(|t| t.asset == asset_id)
}

fn motion_of(clip: &Clip) -> ExplainerMotion {
    let Some(kb) = &clip.ken_burns else {
        return ExplainerMotion::Hold;
    };
    match (kb.from_focus, kb.to_focus) {
        (Some(a), Some(b)) if (a.x - b.x).abs() > 0.001 || (a.y - b.y).abs() > 0.001 => {
            ExplainerMotion::Glide
        }
        (None, Some(_)) | (Some(_), None) => ExplainerMotion::Glide,
        _ => ExplainerMotion::Push,
    }
}

#[allow(unreachable_patterns)]
fn burns_for(motion: ExplainerMotion) -> Option<KenBurns> {
    let push = KenBurns {
        from_scale: 1.0,
        to_scale: 1.12,
        from_focus: Some(Point::CENTER),
        to_focus: Some(Point::CENTER),
        smooth: true,
        phase: [0.0, 1.0],
    };
    match motion {
        ExplainerMotion::Hold => None,
        ExplainerMotion::Push => Some(push.clone()),
        ExplainerMotion::Glide => Some(KenBurns {
            from_scale: 1.06,
            to_scale: 1.12,
            from_focus: Some(Point::new(0.45, 0.5)),
            to_focus: Some(Point::new(0.55, 0.5)),
            smooth: true,
            phase: [0.0, 1.0],
        }),
        // ponytail: a new motion maps to a centered push until this match grows a case
        _ => Some(push),
    }
}

fn capture_transition(project: &Project) -> Option<TransitionLook> {
    let cuts: Vec<Option<&Transition>> = project
        .main()
        .items
        .iter()
        .skip(1)
        .filter_map(|item| item.clip().map(|c| c.transition.as_ref()))
        .collect();
    let (first_at, first) = cuts
        .iter()
        .enumerate()
        .find_map(|(i, t)| t.map(|t| (i, t)))?;
    for every in 1..=cuts.len().max(1) {
        let fits = cuts.iter().enumerate().all(|(i, t)| {
            let on = (i + 1) % every == 0;
            if on {
                t.is_some_and(|t| {
                    t.kind == first.kind && (t.duration - first.duration).abs() < 1e-6
                })
            } else {
                t.is_none()
            }
        });
        if fits {
            return Some(TransitionLook {
                kind: first.kind,
                duration: first.duration,
                every,
            });
        }
    }
    Some(TransitionLook {
        kind: first.kind,
        duration: first.duration,
        every: first_at + 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Anim, Color, Fit, TextPreset, TransitionKind, TreatLook, Treatment};
    use crate::transcript::TranscriptWord;

    fn apply(
        ws: &Workspace,
        project: &mut Project,
        project_dir: &Path,
        skill_dir: &Path,
    ) -> Result<usize> {
        super::apply(ws, project, project_dir, skill_dir, &ApplyInput::default())
    }

    fn ws(root: &Path) -> Workspace {
        Workspace {
            root: root.to_path_buf(),
        }
    }

    fn write_pack(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(LOOK_FILE), body).unwrap();
    }

    fn asset(id: &str, kind: AssetKind, role: AssetRole) -> Asset {
        Asset {
            id: id.into(),
            path: format!("{id}.bin").into(),
            kind,
            role,
            duration: 8.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: kind == AssetKind::Video,
        }
    }

    fn clip(id: &str, asset_id: &str, duration: f64) -> Item {
        Item::new(id, 0.0, duration, ItemBody::Clip(Clip::new(asset_id, 0.0)))
    }

    fn hook(id: &str, font: Option<&str>) -> Item {
        let style = TextStyle {
            font: font.map(str::to_string),
            ..TextStyle::default()
        };
        Item::new(
            id,
            0.2,
            2.0,
            ItemBody::Text(Text {
                text: "Hello".into(),
                preset: TextPreset::Hook,
                style,
                position: None,
                anim_in: crate::project::Anim::Fade,
                anim_out: crate::project::Anim::Fade,
                ..Default::default()
            }),
        )
    }

    #[test]
    fn installed_parts_follow_the_ops_including_trigger_only_overlays() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let root = &ws.skill_dirs()[0];
        let mut p = synthetic_speech();
        p.tracks[2].items.push(hook("manual-hook", None));
        p.normalize();
        let graphite = root.join("veecut-graphite");
        let preview = thumbnail_project(
            &ws,
            &p,
            tmp.path(),
            &graphite,
            &load(&graphite).unwrap(),
            None,
        )
        .unwrap();
        assert!(preview.style_parts.is_empty());
        apply(&ws, &mut p, tmp.path(), &graphite).unwrap();
        assert_eq!(p.tracks, preview.tracks);
        assert_eq!(p.captions, preview.captions);
        assert_eq!(p.style_parts["overlays"].id, "builtin/veecut-graphite");
        assert!(generated(&p).any(|i| i.id.starts_with("look-layer-")));
        let captions = section_plan(
            &ws,
            &p,
            tmp.path(),
            &root.join("veecut-editorial"),
            "captions",
        )
        .unwrap();
        ops::apply_all(&mut p, &captions).unwrap();
        assert_eq!(p.style.as_ref().unwrap().name, "veecut-graphite");
        let source = p.style_parts["captions"].clone();
        assert_eq!(source.id, "builtin/veecut-editorial");
        assert_eq!(
            source.digest.unwrap(),
            crate::skills::check(&ws, "veecut-editorial")
                .unwrap()
                .digest
        );
        let plain = root.join("plain");
        write_pack(
            &plain,
            "schema = 2\nbackground = '#223344'\n[text.lower_third]\nfont = 'Inter'\n",
        );
        std::fs::write(plain.join("SKILL.md"), "Plain").unwrap();
        apply(&ws, &mut p, tmp.path(), &plain).unwrap();
        assert_eq!(p.style_parts["canvas"].id, "local/plain");
        assert_eq!(p.style_parts["captions"].id, "builtin/veecut-editorial");
        assert!(!p.style_parts.contains_key("overlays"));
        assert!(
            !p.style_parts.contains_key("text"),
            "no lower third matched"
        );
        assert!(p.item("manual-hook").is_some());
        let loaded = p.clone();
        apply(&ws, &mut p, tmp.path(), &plain).unwrap();
        assert_eq!(p, loaded);
    }

    #[test]
    fn applied_style_survives_reload_and_undo_reverts_the_whole_batch() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = ws(tmp.path());
        let skill = tmp.path().join("editorial");
        write_pack(&skill, "schema = 1\nbackground = '#112233'\n");
        let path = tmp.path().join(crate::project::PROJECT_FILE);
        let mut project = Project::new("test", VideoKind::Explainer, Canvas::landscape());
        workspace.save_project(tmp.path(), &project).unwrap();
        let before = project.clone();
        apply(&workspace, &mut project, tmp.path(), &skill).unwrap();
        workspace.save_project(tmp.path(), &project).unwrap();
        let reopened = Project::load(&path).unwrap();
        assert_eq!(reopened.style.unwrap().name, "editorial");
        assert_eq!(reopened.canvas.background, Color::rgb(0x11, 0x22, 0x33));
        assert_eq!(workspace.undo(tmp.path()).unwrap(), before);
    }

    #[test]
    fn load_rejects_schema_unknown_keys_and_escaping_refs() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("skill");
        write_pack(&skill, "schema = 3\n");
        let err = load(&skill).unwrap_err().to_string();
        assert!(err.contains("schema"), "{err}");

        write_pack(&skill, "schema = 1\nnope = 1\n");
        let err = format!("{:#}", load(&skill).unwrap_err());
        assert!(err.contains("unknown") || err.contains("nope"), "{err}");

        write_pack(&skill, "schema = 1\n[look]\nnope = 1\n");
        let err = format!("{:#}", load(&skill).unwrap_err());
        assert!(err.contains("unknown look field"), "{err}");

        write_pack(&skill, "schema = 1\nfonts = [\"../secret.ttf\"]\n");
        let err = load(&skill).unwrap_err().to_string();
        assert!(err.contains("escapes"), "{err}");

        write_pack(&skill, "schema = 1\nfonts = [\"/etc/passwd\"]\n");
        let err = load(&skill).unwrap_err().to_string();
        assert!(err.contains("escapes"), "{err}");

        write_pack(&skill, "schema = 1\nfonts = [\"fonts/missing.ttf\"]\n");
        let err = load(&skill).unwrap_err().to_string();
        assert!(err.contains("missing"), "{err}");

        std::fs::create_dir(skill.join("fonts")).unwrap();
        let ttf =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/Anton/Anton-Regular.ttf");
        std::fs::copy(&ttf, skill.join("fonts/Anton-Regular.ttf")).unwrap();
        write_pack(&skill, "schema = 1\n[sound]\ntext = \"kit:tick\"\n");
        let pack = load(&skill).unwrap();
        assert_eq!(pack.schema, 1);
        assert_eq!(pack.fonts, vec!["fonts/Anton-Regular.ttf".to_string()]);
        assert_eq!(pack.sound.unwrap().text.as_deref(), Some("kit:tick"));
    }

    #[test]
    fn apply_is_one_atomic_batch_and_skips_the_speaker() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("skill");
        write_pack(
            &skill,
            r##"
schema = 1
background = "#112233"
[captions]
size = 0.08
color = "#00FF00"
[text.hook]
font = "Anton"
[clips]
fit = "contain"
[clips.grade]
look = "mono"
"##,
        );
        let mut project = Project::new("talk", VideoKind::TalkingHeadShort, Canvas::vertical());
        project
            .assets
            .push(asset("speaker", AssetKind::Video, AssetRole::Source));
        project
            .assets
            .push(asset("still", AssetKind::Image, AssetRole::Broll));
        project.main_mut().items.push(clip("talk", "speaker", 4.0));
        project.tracks[1].items.push(clip("still-1", "still", 2.0));
        project.tracks[2].items.push(hook("hook-1", None));
        Transcript {
            asset: "speaker".into(),
            provider: "test".into(),
            language: None,
            duration: 4.0,
            words: vec![TranscriptWord {
                text: "hi".into(),
                start: 0.0,
                end: 0.4,
                confidence: None,
            }],
        }
        .save(&tmp.path().join("transcript.json"))
        .unwrap();

        let workspace = ws(tmp.path());
        let ops = ops_for(
            &workspace,
            &project,
            tmp.path(),
            &skill,
            &load(&skill).unwrap(),
        )
        .unwrap();
        assert!(ops.len() > 1, "{ops:?}");
        let mut doomed = project.clone();
        let mut bad = ops.clone();
        bad.push(Op::Set {
            path: "/canvas/width".into(),
            value: json!("nope"),
        });
        assert!(crate::ops::apply_all(&mut doomed, &bad).is_err());
        assert_eq!(doomed, project);

        let n = apply(&workspace, &mut project, tmp.path(), &skill).unwrap();
        assert_eq!(n, ops.len());
        assert_eq!(project.captions.size, 0.08);
        assert_eq!(project.captions.color, Color::parse("#00FF00").unwrap());
        assert_eq!(project.canvas.background, Color::parse("#112233").unwrap());
        let styled = match &project.tracks[2].items[0].body {
            ItemBody::Text(text) => text.style.font.as_deref(),
            _ => None,
        };
        assert_eq!(styled, Some("Anton"));
        let still = project.tracks[1].items[0].clip().unwrap();
        assert_eq!(still.fit, Fit::Contain);
        assert_eq!(still.grade.as_ref().map(|g| g.look), Some(TreatLook::Mono));
        let speaker = project.main().items[0].clip().unwrap();
        assert!(speaker.grade.is_none());
        assert_eq!(speaker.fit, Fit::Cover);

        project.tracks[2].items.push(hook("hook-2", Some("Inter")));
        apply(&workspace, &mut project, tmp.path(), &skill).unwrap();
        for item in &project.tracks[2].items {
            let ItemBody::Text(text) = &item.body else {
                continue;
            };
            assert_eq!(text.style.font.as_deref(), Some("Anton"));
        }

        let mut doc = Project::new("doc", VideoKind::Documentary, Canvas::vertical());
        doc.assets
            .push(asset("speaker", AssetKind::Video, AssetRole::Source));
        doc.assets
            .push(asset("found", AssetKind::Video, AssetRole::Broll));
        doc.main_mut().items.push(clip("talk", "speaker", 3.0));
        doc.main_mut().items.push(clip("found-1", "found", 2.0));
        Transcript {
            asset: "speaker".into(),
            provider: "test".into(),
            language: None,
            duration: 3.0,
            words: vec![TranscriptWord {
                text: "hi".into(),
                start: 0.0,
                end: 0.3,
                confidence: None,
            }],
        }
        .save(&tmp.path().join("transcript.json"))
        .unwrap();
        apply(&workspace, &mut doc, tmp.path(), &skill).unwrap();
        assert!(doc.main().items[0].clip().unwrap().grade.is_none());
        assert_eq!(
            doc.main().items[1]
                .clip()
                .unwrap()
                .grade
                .as_ref()
                .map(|g| g.look),
            Some(TreatLook::Mono)
        );
    }

    #[test]
    fn saved_mix_applies_only_selected_parts_and_never_embeds_story_or_trigger_words() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let ws = Workspace::init(dir).unwrap();
        let mut source = synthetic_speech();
        source.captions.size = 0.097;
        source.tracks[2].items.push(hook("story", Some("Anton")));
        source.tracks[2].items.push(hook("look-layer-1", None));
        let mut fixed = hook("look-overlay-1", None);
        if let ItemBody::Text(text) = &mut fixed.body {
            text.text = "Score".into();
        }
        source.tracks[2].items.push(fixed);
        source.normalize();
        let capture = || MixCapture::new(&ws, &source, dir);
        let overlays = capture().select(&["overlays".into()]).unwrap();
        assert_eq!(overlays.overlays.len(), 1);
        assert_eq!(overlays.overlays[0].text, "Score");
        assert!(!toml::to_string(&overlays).unwrap().contains("Hello"));
        let pack = capture()
            .select(&["captions".into(), "look".into()])
            .unwrap();
        let dest = crate::skills::new_skill(&ws, "news", "News mix", Some(pack)).unwrap();
        let saved = load(&dest).unwrap();
        assert_eq!(saved.sections(), ["look", "captions"]);
        assert_eq!(saved.pack.as_ref().unwrap().requires, ["parts_only"]);
        let text = std::fs::read_to_string(dest.join(LOOK_FILE)).unwrap();
        for private in ["Score", "Hello", "Moon", "pic-a.bin", "Anton"] {
            assert!(!text.contains(private), "{private} leaked into the mix");
        }
        let mut target = synthetic_speech();
        let graphite = ws.skill_dirs()[0].join("veecut-graphite");
        apply(&ws, &mut target, dir, &graphite).unwrap();
        let before = target.clone();
        let preview = thumbnail_project(&ws, &target, dir, &dest, &saved, None).unwrap();
        assert!(thumbnail_project(&ws, &target, dir, &dest, &saved, Some("music")).is_err());
        apply(&ws, &mut target, dir, &dest).unwrap();
        assert_eq!(target.captions, source.captions);
        assert_eq!(preview.captions, target.captions);
        assert_eq!(target.style, before.style);
        assert_eq!(target.tracks, before.tracks);
        assert_eq!(preview.tracks, before.tracks);
        assert_eq!(target.style_parts["captions"].id, "local/news");
        assert_eq!(
            target.style_parts["overlays"],
            before.style_parts["overlays"]
        );
        assert!(generated(&target).any(|i| i.id.starts_with("look-layer-")));
    }

    #[test]
    fn mix_captures_verified_kit_rules_but_refuses_changed_missing_or_file_based_audio() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ws = Workspace::init(dir).unwrap();
        let mut project = synthetic_speech();
        let kit = sfx::kit(&ws).unwrap();
        let bed = kit
            .iter()
            .find(|s| s.sound == sfx::Sound::Chiptune)
            .unwrap();
        let mut music = asset("bed", AssetKind::Audio, AssetRole::Music);
        music.path = bed.path.clone();
        music.duration = bed.duration;
        project.assets.push(music);
        let pack_dir = ws.skill_dirs()[0].join("veecut-arcade");
        let ops = section_plan(&ws, &project, dir, &pack_dir, "music").unwrap();
        ops::apply_all(&mut project, &ops).unwrap();
        let pick = || MixCapture::new(&ws, &project, dir).select(&["music".into()]);
        let pack = pick().unwrap();
        assert_eq!(pack.sections(), ["music"]);
        let sound = pack.sound.as_ref().unwrap();
        assert_eq!(sound.music.as_deref(), Some("kit:chiptune"));
        assert_eq!(sound.music_db, Some(-20.0));
        let own = crate::skills::new_skill(&ws, "loop-only", "Loop", Some(pack)).unwrap();
        std::fs::write(pack_dir.join("SKILL.md"), "changed").unwrap();
        assert!(pick().unwrap_err().to_string().contains("Pack changed"));
        std::fs::rename(&pack_dir, dir.join("set-aside")).unwrap();
        assert!(pick().unwrap_err().to_string().contains("Not installed"));
        assert_eq!(
            load(&own).unwrap().sound.unwrap().music.as_deref(),
            Some("kit:chiptune")
        );
        assert!(
            MixCapture::new(&ws, &project, dir)
                .select(&["captions".into()])
                .is_ok()
        );

        let external = ws.skill_dirs()[0].join("local-audio");
        write_pack(&external, "schema = 2\n[sound]\nmusic = 'personal.wav'\n");
        std::fs::write(external.join("SKILL.md"), "local").unwrap();
        std::fs::copy(&bed.path, external.join("personal.wav")).unwrap();
        let mut external_bed = asset("external", AssetKind::Audio, AssetRole::Music);
        external_bed.path = external.join("personal.wav");
        project.assets.push(external_bed);
        let ops = section_plan(&ws, &project, dir, &external, "music").unwrap();
        ops::apply_all(&mut project, &ops).unwrap();
        let capture = MixCapture::new(&ws, &project, dir);
        assert!(
            capture
                .select(&["music".into()])
                .unwrap_err()
                .to_string()
                .contains("sound files")
        );
    }

    #[test]
    fn capture_apply_round_trip_reproduces_the_look() {
        let tmp = tempfile::tempdir().unwrap();
        let mut source = Project::new("a", VideoKind::Explainer, Canvas::square());
        source
            .assets
            .push(asset("pic", AssetKind::Image, AssetRole::Image));
        source.main_mut().items.push(clip("c1", "pic", 2.0));
        source.main_mut().items.push(clip("c2", "pic", 2.0));
        source.tracks[2].items.push(hook("hook", Some("Anton")));
        source.captions.size = 0.125;
        source.captions.color = Color::parse("#ABCDEF").unwrap();
        source.canvas.background = Color::parse("#010203").unwrap();
        source.look.preset = crate::project::LookPreset::Warm;
        source.look.contrast = 0.25;
        // The colors of this project's own file stay behind; a built-in filter goes along.
        let filter = |look| crate::project::Filter { look, amount: 0.6 };
        let lut = crate::project::FilterLook::Lut { asset: "x".into() };
        source.look.filter = Some(filter(lut));
        assert_eq!(capture(&source).look.unwrap().filter, None);
        source.look.filter = Some(filter(crate::project::FilterLook::Golden));
        let visual = source.main_mut().items[0].clip_mut().unwrap();
        visual.fit = Fit::Contain;
        visual.grade = Some(Treatment {
            look: TreatLook::Teal,
            ..Treatment::default()
        });
        visual.ken_burns = burns_for(ExplainerMotion::Push);
        source.main_mut().items[1].clip_mut().unwrap().transition = Some(Transition {
            kind: TransitionKind::Dip,
            duration: 0.4,
        });

        let pack = capture(&source);
        let skill = tmp.path().join("skill");
        std::fs::create_dir(&skill).unwrap();
        std::fs::write(
            skill.join(LOOK_FILE),
            toml::to_string_pretty(&pack).unwrap(),
        )
        .unwrap();
        let loaded = load(&skill).unwrap();
        assert_eq!(loaded.schema, 2);
        assert!(loaded.fonts.is_empty());
        assert!(loaded.sound.is_none());

        let mut other = Project::new("b", VideoKind::Explainer, Canvas::square());
        other
            .assets
            .push(asset("pic", AssetKind::Image, AssetRole::Image));
        other.main_mut().items.push(clip("c1", "pic", 2.0));
        other.main_mut().items.push(clip("c2", "pic", 2.0));
        other.tracks[2].items.push(hook("hook", Some("Inter")));
        other.captions.size = 0.02;
        other.look.preset = crate::project::LookPreset::Cool;
        apply(&ws(tmp.path()), &mut other, tmp.path(), &skill).unwrap();

        assert_eq!(other.captions, source.captions);
        assert_eq!(other.look, source.look);
        assert_eq!(other.canvas.background, source.canvas.background);
        let font = match &other.tracks[2].items[0].body {
            ItemBody::Text(text) => text.style.font.clone(),
            _ => None,
        };
        assert_eq!(font.as_deref(), Some("Anton"));
        let first = other.main().items[0].clip().unwrap();
        assert_eq!(first.fit, Fit::Contain);
        assert_eq!(first.grade.as_ref().map(|g| g.look), Some(TreatLook::Teal));
        assert_eq!(first.ken_burns, burns_for(ExplainerMotion::Push));
        assert_eq!(
            other.main().items[1].clip().unwrap().transition,
            Some(Transition {
                kind: TransitionKind::Dip,
                duration: 0.4,
            })
        );
        let again = capture(&other);
        assert_eq!(again.clips, pack.clips);
        assert_eq!(again.transitions, pack.transitions);
        assert_eq!(again.background, pack.background);
    }

    #[test]
    fn overlays_parse_apply_and_capture_with_open_project_end() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("look");
        write_pack(
            &skill,
            r##"
schema = 1
[text.marker]
font = "Inter"
accent = "#D97757"
[[overlays]]
preset = "marker"
text = "Evidence"
start = 1.0
end = 2.0
position = { x = 0.5, y = 0.3 }
anim_in = "wipe"
anim_out = "fade"
[overlays.style]
color = "#1C1B1E"
[[overlays]]
preset = "meter"
text = "HP"
"##,
        );
        let pack = load(&skill).unwrap();
        assert_eq!(pack.overlays.len(), 2);
        let mut project = Project::new("test", VideoKind::Explainer, Canvas::vertical());
        project
            .assets
            .push(asset("pic", AssetKind::Image, AssetRole::Image));
        project.main_mut().items.push(clip("c1", "pic", 4.0));
        project.tracks[2].items.push(hook("manual-hook", None));
        apply(&ws(tmp.path()), &mut project, tmp.path(), &skill).unwrap();
        let overlays: Vec<_> = project
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter(|item| item.id.starts_with("look-overlay-"))
            .collect();
        assert_eq!(overlays.len(), 2);
        let marker = overlays.iter().find(|item| item.start == 1.0).unwrap();
        let ItemBody::Text(text) = &marker.body else {
            panic!("expected text")
        };
        assert_eq!(text.position, Some(Point { x: 0.5, y: 0.3 }));
        assert_eq!(text.anim_in, Anim::Wipe);
        assert_eq!(text.style.font.as_deref(), Some("Inter"));
        assert_eq!(text.style.color, Some(Color::parse("#1C1B1E").unwrap()));
        let captured = capture(&project);
        assert_eq!(
            captured.overlays.len(),
            2,
            "ordinary story text must not become decoration"
        );
        assert!(
            captured
                .overlays
                .iter()
                .any(|o| o.preset == TextPreset::Meter && o.end.is_none())
        );
        assert!(
            captured
                .overlays
                .iter()
                .any(|o| o.preset == TextPreset::Marker && o.end == Some(2.0))
        );
        let json = serde_json::to_value(&project).unwrap();
        write_pack(
            &skill,
            "schema = 1\n[[overlays]]\npreset = \"meter\"\nstart = -1.0\n",
        );
        assert!(apply(&ws(tmp.path()), &mut project, tmp.path(), &skill).is_err());
        assert_eq!(serde_json::to_value(&project).unwrap(), json);
    }

    #[test]
    fn caption_section_takes_only_the_caption_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("look");
        write_pack(
            &skill,
            include_str!("../../skill/looks/editorial/veecut.toml"),
        );
        let mut project = Project::new("test", VideoKind::Explainer, Canvas::vertical());
        project.tracks[2].items.push(hook("manual-hook", None));
        project.normalize();
        let before = project.clone();
        let ops = section_plan(&ws(tmp.path()), &project, tmp.path(), &skill, "captions").unwrap();
        ops::apply_all(&mut project, &ops).unwrap();
        let patch = load(&skill).unwrap().captions.unwrap();
        assert_eq!(Some(project.captions.mode), patch.mode);
        assert_eq!(Some(project.captions.highlight), patch.highlight);
        // Nothing but the captions (and fonts) changed, and no style is recorded as applied.
        let mut rest = project.clone();
        rest.captions = before.captions.clone();
        rest.fonts = before.fonts.clone();
        assert_eq!(rest, before);
        assert!(project.style.is_none());

        write_pack(&skill, "schema = 1\nbackground = \"#000000\"\n");
        let error =
            section_plan(&ws(tmp.path()), &project, tmp.path(), &skill, "captions").unwrap_err();
        assert!(
            error.to_string().contains("no captions section"),
            "{error:#}"
        );
    }

    #[test]
    fn reapply_replaces_generated_overlays_cues_and_looped_kit_bed_only() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = ws(tmp.path());
        let skill = tmp.path().join("look");
        write_pack(&skill, include_str!("../../skill/looks/arcade/veecut.toml"));
        let mut project = Project::new("test", VideoKind::Explainer, Canvas::vertical());
        let mut pic = asset("pic", AssetKind::Image, AssetRole::Image);
        pic.duration = 40.0;
        project.assets.push(pic);
        project.main_mut().items.push(clip("c1", "pic", 18.0));
        project.main_mut().items.push(clip("c2", "pic", 18.0));
        project.tracks[2].items.push(hook("manual-hook", None));
        project.normalize();
        // Register the generated bed without a media probe: no fixture media or ffmpeg needed.
        let bed = sfx::kit(&workspace)
            .unwrap()
            .into_iter()
            .find(|entry| entry.sound == sfx::Sound::Chiptune)
            .unwrap();
        let mut music = asset("bed", AssetKind::Audio, AssetRole::Music);
        music.path = bed.path;
        music.duration = bed.duration;
        project.assets.push(music);
        apply(&workspace, &mut project, tmp.path(), &skill).unwrap();
        let generated: Vec<_> = project
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter(|item| item.id.starts_with("look-"))
            .cloned()
            .collect();
        assert!(
            generated
                .iter()
                .any(|item| matches!(item.body, ItemBody::Text(_)))
        );
        let beds: Vec<_> = generated
            .iter()
            .filter(|item| item.clip().is_some_and(|c| c.asset == "bed"))
            .collect();
        assert_eq!(beds.len(), 2, "a long kit sound loops as a bed, not a cue");
        assert!((beds.iter().map(|item| item.duration).sum::<f64>() - 36.0).abs() < 0.001);
        assert!(
            beds.iter()
                .all(|item| (item.clip().unwrap().volume - 0.1).abs() < 0.0001)
        );
        let mut manual = generated
            .iter()
            .find(|item| item.clip().is_some())
            .unwrap()
            .clone();
        manual.id = "manual-audio".into();
        let track = project
            .tracks
            .iter_mut()
            .find(|track| track.kind == TrackKind::Audio)
            .unwrap();
        track.items.push(manual.clone());
        let asset_count = project.assets.len();
        apply(&workspace, &mut project, tmp.path(), &skill).unwrap();
        let again: Vec<_> = project
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter(|item| item.id.starts_with("look-"))
            .cloned()
            .collect();
        assert_eq!(again, generated);
        assert_eq!(project.assets.len(), asset_count);
        assert_eq!(project.item("manual-audio"), Some(&manual));
        assert!(project.item("manual-hook").is_some());
        write_pack(&skill, "schema = 1\n");
        apply(&workspace, &mut project, tmp.path(), &skill).unwrap();
        assert!(
            project
                .tracks
                .iter()
                .flat_map(|track| &track.items)
                .all(|item| !item.id.starts_with("look-"))
        );
        assert_eq!(project.item("manual-audio"), Some(&manual));
    }

    #[test]
    fn music_section_takes_only_the_bed_and_replaces_an_earlier_one() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = ws(tmp.path());
        let skill = tmp.path().join("look");
        write_pack(&skill, include_str!("../../skill/looks/arcade/veecut.toml"));
        let mut project = Project::new("test", VideoKind::Explainer, Canvas::vertical());
        let mut pic = asset("pic", AssetKind::Image, AssetRole::Image);
        pic.duration = 40.0;
        project.assets.push(pic);
        project.main_mut().items.push(clip("c1", "pic", 18.0));
        project.main_mut().items.push(clip("c2", "pic", 18.0));
        project.tracks[2].items.push(hook("manual-hook", None));
        project.normalize();
        let bed = sfx::kit(&workspace)
            .unwrap()
            .into_iter()
            .find(|entry| entry.sound == sfx::Sound::Chiptune)
            .unwrap();
        let mut music = asset("bed", AssetKind::Audio, AssetRole::Music);
        music.path = bed.path;
        music.duration = bed.duration;
        project.assets.push(music);
        let before = project.clone();
        let ops = section_plan(&workspace, &project, tmp.path(), &skill, "music").unwrap();
        ops::apply_all(&mut project, &ops).unwrap();
        let beds = |p: &Project| -> Vec<Item> {
            p.tracks
                .iter()
                .flat_map(|t| &t.items)
                .filter(|i| i.id.starts_with("look-"))
                .cloned()
                .collect()
        };
        let first = beds(&project);
        assert_eq!(first.len(), 2, "the bed loops over the 36 s edit");
        assert!(
            first
                .iter()
                .all(|i| i.clip().is_some_and(|c| c.asset == "bed"))
        );
        // No text, cues, captions or style from the rest of Arcade.
        assert_eq!(project.captions, before.captions);
        assert!(project.style.is_none());
        assert!(project.item("manual-hook").is_some());
        // Taking the music again replaces the bed instead of stacking a second one.
        let ops = section_plan(&workspace, &project, tmp.path(), &skill, "music").unwrap();
        ops::apply_all(&mut project, &ops).unwrap();
        assert_eq!(beds(&project).len(), 2);

        write_pack(&skill, "schema = 1\n[sound]\ncut = \"kit:blip\"\n");
        let error = section_plan(&workspace, &project, tmp.path(), &skill, "music").unwrap_err();
        assert!(error.to_string().contains("no music"), "{error:#}");
    }

    #[test]
    fn clip_section_keeps_the_speaker_and_grades_other_documentary_shots() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = ws(tmp.path());
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("skill/looks/editorial");
        let mut project = Project::new("doc", VideoKind::Documentary, Canvas::landscape());
        for id in ["speaker", "cutaway"] {
            project
                .assets
                .push(asset(id, AssetKind::Video, AssetRole::Source));
            project
                .main_mut()
                .items
                .push(clip(&format!("shot-{id}"), id, 2.0));
        }
        std::fs::write(tmp.path().join("transcript-speaker.json"), "{}").unwrap();
        project.normalize();
        let before = project.clone();
        let batch = section_plan(&workspace, &project, tmp.path(), &dir, "clips").unwrap();
        ops::apply_all(&mut project, &batch).unwrap();
        assert_eq!(project.item("shot-speaker"), before.item("shot-speaker"));
        assert_eq!(
            project
                .item("shot-cutaway")
                .unwrap()
                .clip()
                .unwrap()
                .grade
                .as_ref()
                .unwrap()
                .look,
            TreatLook::SoftMono
        );
        let mut rest = project.clone();
        rest.item_mut("shot-cutaway")
            .unwrap()
            .clip_mut()
            .unwrap()
            .grade = None;
        assert_eq!(rest, before);
    }

    #[test]
    fn overlay_section_replaces_trigger_layers_and_cues_without_taking_caption_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = ws(tmp.path());
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("skill/looks/graphite");
        let mut project = synthetic_speech();
        project.tracks[2].items.push(hook("manual-hook", None));
        project.normalize();
        let before = project.clone();
        let batch = section_plan(&workspace, &project, tmp.path(), &dir, "overlays").unwrap();
        ops::apply_all(&mut project, &batch).unwrap();
        assert!(generated(&project).any(|item| item.id.starts_with("look-layer-")));
        assert!(generated(&project).any(|item| item.id.starts_with("look-cue-")));
        let mut rest = project.clone();
        for track in &mut rest.tracks {
            track.items.retain(|item| !item.id.starts_with("look-"));
        }
        rest.tracks
            .retain(|track| before.track(&track.id).is_some());
        rest.assets = before.assets.clone();
        rest.sources = before.sources.clone();
        rest.fonts = before.fonts.clone();
        // Trigger layers require schema 2; removing them restores the schema-1 fixture.
        assert_eq!(project.version, 2);
        rest.version = before.version;
        assert_eq!(rest, before);
        let once = project.clone();
        let batch = section_plan(&workspace, &project, tmp.path(), &dir, "overlays").unwrap();
        ops::apply_all(&mut project, &batch).unwrap();
        assert_eq!(project, once);
    }

    #[test]
    fn declared_sections_are_isolated_and_repeatable() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = ws(tmp.path());
        let builtins = Path::new(env!("CARGO_MANIFEST_DIR")).join("skill/looks");
        // Built-ins do not currently declare a whole-frame look; keep the rest of Editorial.
        let colour = tmp.path().join("colour");
        write_pack(
            &colour,
            &format!(
                "{}\n[look]\npreset = 'warm'\n",
                include_str!("../../skill/looks/editorial/veecut.toml")
            ),
        );
        for section in SECTION_NAMES {
            let dir = if section == "look" {
                colour.clone()
            } else {
                builtins.join("arcade")
            };
            let mut project = synthetic_speech();
            project.tracks[2].items.push(hook("manual-hook", None));
            let mut untouched = hook("manual-other", None);
            if let ItemBody::Text(text) = &mut untouched.body {
                text.preset = TextPreset::LowerThird;
            }
            project.tracks[2].items.push(untouched);
            for (id, role) in [("old-bed", AssetRole::Music), ("old-hit", AssetRole::Sfx)] {
                project.assets.push(asset(id, AssetKind::Audio, role));
            }
            project.tracks.push(Track {
                id: "audio".into(),
                name: "Audio".into(),
                kind: TrackKind::Audio,
                muted: false,
                hidden: false,
                locked: false,
                items: vec![
                    clip("look-sound-bed", "old-bed", 1.0),
                    clip("look-sound-hit", "old-hit", 0.2),
                    clip("manual-audio", "old-bed", 1.0),
                ],
            });
            project.tracks[2].items.push(hook("look-overlay-old", None));
            project.style = Some(AppliedStyle {
                name: "previous".into(),
                vars: BTreeMap::new(),
                slots: BTreeMap::new(),
            });
            project.version = 2;
            let bed = sfx::kit(&workspace)
                .unwrap()
                .into_iter()
                .find(|entry| entry.sound == sfx::Sound::Chiptune)
                .unwrap();
            let mut music = asset("bed", AssetKind::Audio, AssetRole::Music);
            music.path = bed.path;
            music.duration = bed.duration;
            project.assets.push(music);
            project.normalize();
            let before = project.clone();
            let preview = thumbnail_project(
                &workspace,
                &project,
                tmp.path(),
                &dir,
                &load(&dir).unwrap(),
                Some(section),
            )
            .unwrap();
            let batch = section_plan(&workspace, &project, tmp.path(), &dir, section).unwrap();
            ops::apply_all(&mut project, &batch).unwrap();
            assert_ne!(project, before, "{section} must take effect");
            assert_eq!(preview, project, "{section} preview disagrees with Apply");
            assert_eq!(project.style, before.style, "{section}");
            assert_eq!(
                project.item("manual-other"),
                before.item("manual-other"),
                "{section}"
            );
            let mut rest = project.clone();
            match section {
                "canvas" => {
                    assert_eq!(project.canvas.width, 1080);
                    rest.canvas = before.canvas.clone();
                }
                "look" => {
                    assert_eq!(project.look.preset, crate::project::LookPreset::Warm);
                    rest.look = before.look.clone();
                }
                "captions" => {
                    assert_eq!(project.captions.font, "Press Start 2P");
                    rest.captions = before.captions.clone();
                }
                "text" | "clips" | "transitions" => {
                    for track in &mut rest.tracks {
                        for item in &mut track.items {
                            let old = before.item(&item.id).unwrap();
                            match (&mut item.body, &old.body, section) {
                                (ItemBody::Text(text), ItemBody::Text(old), "text") => {
                                    text.style = old.style.clone();
                                }
                                (ItemBody::Clip(clip), ItemBody::Clip(old), "clips") => {
                                    clip.grade = old.grade.clone();
                                    clip.fit = old.fit;
                                    clip.ken_burns = old.ken_burns.clone();
                                }
                                (ItemBody::Clip(clip), ItemBody::Clip(old), "transitions") => {
                                    clip.transition = old.transition.clone();
                                }
                                _ => {}
                            }
                        }
                    }
                    if section == "text" {
                        let ItemBody::Text(text) = &project.item("manual-hook").unwrap().body
                        else {
                            panic!()
                        };
                        assert_eq!(text.style.font.as_deref(), Some("Press Start 2P"));
                    } else if section == "clips" {
                        assert_eq!(
                            project.main().items[0]
                                .clip()
                                .unwrap()
                                .grade
                                .as_ref()
                                .unwrap()
                                .pixelate,
                            0.012
                        );
                    } else {
                        assert_eq!(
                            project.main().items[1]
                                .clip()
                                .unwrap()
                                .transition
                                .as_ref()
                                .unwrap()
                                .kind,
                            TransitionKind::Pixelate
                        );
                    }
                }
                "music" | "sfx" | "overlays" => {
                    let selected = |item: &Item, p: &Project| {
                        if !item.id.starts_with("look-") {
                            return false;
                        }
                        let role = item.clip().and_then(|c| p.asset(&c.asset)).map(|a| a.role);
                        match section {
                            "music" => role == Some(AssetRole::Music),
                            "sfx" => role == Some(AssetRole::Sfx),
                            _ => matches!(item.body, ItemBody::Text(_)),
                        }
                    };
                    assert!(
                        project
                            .tracks
                            .iter()
                            .flat_map(|t| &t.items)
                            .any(|i| selected(i, &project))
                    );
                    let old_id = match section {
                        "music" => "look-sound-bed",
                        "sfx" => "look-sound-hit",
                        _ => "look-overlay-old",
                    };
                    assert!(
                        project.item(old_id).is_none(),
                        "{section} replaces old items"
                    );
                    for track in &mut rest.tracks {
                        track.items.retain(|item| !selected(item, &project));
                        if let Some(old) = before.track(&track.id) {
                            track.items.extend(
                                old.items
                                    .iter()
                                    .filter(|item| selected(item, &before))
                                    .cloned(),
                            );
                            track
                                .items
                                .sort_by_key(|item| old.items.iter().position(|i| i.id == item.id));
                        }
                    }
                    rest.tracks.retain(|track| {
                        before.track(&track.id).is_some() || !track.items.is_empty()
                    });
                    for old in &before.assets {
                        assert_eq!(
                            project.asset(&old.id),
                            Some(old),
                            "{section} preserves existing assets"
                        );
                    }
                    rest.assets = before.assets.clone();
                    rest.sources = before.sources.clone();
                }
                _ => unreachable!(),
            }
            if matches!(section, "captions" | "text" | "overlays") {
                rest.fonts = before.fonts.clone();
            }
            rest.normalize();
            assert_eq!(rest, before, "{section} changed an unrelated part");
            let once = project.clone();
            let batch = section_plan(&workspace, &project, tmp.path(), &dir, section).unwrap();
            ops::apply_all(&mut project, &batch).unwrap();
            assert_eq!(
                project, once,
                "{section} must not stack items or dependencies"
            );
        }
        let error = section_plan(
            &workspace,
            &synthetic_speech(),
            tmp.path(),
            &builtins.join("editorial"),
            "music",
        )
        .unwrap_err();
        assert!(error.to_string().contains("music"), "{error:#}");
        assert!(
            error
                .to_string()
                .contains("canvas, captions, text, clips, transitions, sfx"),
            "{error:#}"
        );
        assert!(
            section_plan(
                &workspace,
                &synthetic_speech(),
                tmp.path(),
                &builtins.join("arcade"),
                "unknown"
            )
            .is_err()
        );
    }

    #[test]
    fn every_built_in_look_can_be_shown_without_an_edit() {
        let temp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(temp.path()).unwrap();
        let mut shown = Vec::new();
        for name in ["arcade", "editorial", "graphite", "skylight"] {
            let dir = ws.skill_dirs()[0].join(format!("veecut-{name}"));
            let picture = sample(&ws, &dir, &load(&dir).unwrap(), (128, 160));
            let picture = picture.unwrap_or_else(|error| panic!("{name}: {error:#}"));
            assert_eq!((picture.width(), picture.height()), (128, 160));
            assert!(!shown.contains(&picture.data().to_vec()), "{name}");
            shown.push(picture.data().to_vec());
        }
    }

    fn synthetic_speech() -> Project {
        use crate::project::{Caption, Word};
        let mut project = Project::new("style fixture", VideoKind::Explainer, Canvas::landscape());
        for id in ["pic-a", "pic-b"] {
            project
                .assets
                .push(asset(id, AssetKind::Image, AssetRole::Image));
            project
                .main_mut()
                .items
                .push(clip(id.replace("pic", "main").as_str(), id, 2.0));
        }
        let ti = project.track_of_kind(TrackKind::Captions).unwrap();
        for (i, (at, first, emphasized, second, also_emphasized)) in [
            (0.5, "Moon", true, "rose", false),
            (1.3, "over", false, "2026.", true),
            (2.2, "again", true, "and stars!", false),
        ]
        .into_iter()
        .enumerate()
        {
            let words = [(first, emphasized), (second, also_emphasized)]
                .into_iter()
                .enumerate()
                .map(|(n, (text, emphasis))| Word {
                    text: text.into(),
                    start: n as f64 * 0.4,
                    end: n as f64 * 0.4 + 0.3,
                    emphasis,
                })
                .collect();
            project.tracks[ti].items.push(Item::new(
                format!("cap-{i}"),
                at,
                0.7,
                ItemBody::Caption(Caption { words }),
            ));
        }
        project.normalize();
        project
    }

    fn generated(project: &Project) -> impl Iterator<Item = &Item> {
        project
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .filter(|i| i.id.starts_with("look-"))
    }

    fn register_pack_media(project: &mut Project, dir: &Path) {
        for folder in ["assets", "sounds"] {
            let Ok(entries) = std::fs::read_dir(dir.join(folder)) else {
                continue;
            };
            let mut paths: Vec<_> = entries.map(|e| e.unwrap().path()).collect();
            paths.sort();
            for path in paths {
                let id = format!("look-asset-{}", project.assets.len());
                let (kind, role, duration) = match path.extension().and_then(|s| s.to_str()) {
                    Some("png") => (AssetKind::Image, AssetRole::Broll, 0.0),
                    Some("wav") => {
                        let wav = hound::WavReader::open(&path).unwrap();
                        (
                            AssetKind::Audio,
                            AssetRole::Sfx,
                            f64::from(wav.duration()) / f64::from(wav.spec().sample_rate),
                        )
                    }
                    _ => continue,
                };
                let mut a = asset(&id, kind, role);
                a.path = path;
                a.duration = duration;
                a.has_audio = kind == AssetKind::Audio;
                project.assets.push(a);
            }
        }
    }

    #[test]
    fn shipped_packs_and_frozen_schema_one_apply_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = ws(tmp.path());
        let engine = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut dirs = Vec::new();
        for root in [engine.join("skill/looks"), engine.join("../../looks")] {
            for entry in std::fs::read_dir(root).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    dirs.push((2, entry.path()));
                }
            }
        }
        for (name, text) in [
            ("arcade", include_str!("testdata/arcade-v1.toml")),
            ("editorial", include_str!("testdata/editorial-v1.toml")),
        ] {
            let dir = tmp.path().join(name);
            write_pack(&dir, text);
            dirs.push((1, dir));
        }
        let kit = sfx::kit(&workspace).unwrap();
        let mut arcade_items = None;
        for (schema, dir) in dirs {
            let pack = load(&dir).unwrap_or_else(|err| panic!("{}: {err:#}", dir.display()));
            assert_eq!(pack.schema, schema);
            assert!(
                pack.pack
                    .as_ref()
                    .is_none_or(|m| m.missing_capabilities().is_empty())
            );
            // Each build ships its own copy of the built-in packs, so they declare all they use.
            // The add-ons in `looks/` are downloaded by every released VeeCut, and the older
            // ones do not know the newer capability names: their lists grow only after a
            // release that knows them.
            if schema == 2 && dir.starts_with(engine.join("skill/looks")) {
                assert_eq!(
                    pack.undeclared_capabilities(),
                    Vec::<&str>::new(),
                    "{}",
                    dir.display()
                );
            }
            let mut project = synthetic_speech();
            register_pack_media(&mut project, &dir);
            for (i, k) in kit.iter().enumerate() {
                let mut a = asset(&format!("kit-{i}"), AssetKind::Audio, AssetRole::Music);
                a.path = k.path.clone();
                a.duration = k.duration;
                a.has_audio = true;
                project.assets.push(a);
            }
            let end = project.duration();
            let input = ApplyInput::default();
            let ops =
                ops_for_with_input(&workspace, &project, tmp.path(), &dir, &pack, &input).unwrap();
            let repeat_ops =
                ops_for_with_input(&workspace, &project, tmp.path(), &dir, &pack, &input).unwrap();
            assert_eq!(
                serde_json::to_vec(&ops).unwrap(),
                serde_json::to_vec(&repeat_ops).unwrap()
            );
            apply(&workspace, &mut project, tmp.path(), &dir)
                .unwrap_or_else(|err| panic!("{}: {err:#}", dir.display()));
            assert!(generated(&project).all(|i| i.end() <= end + 1e-9));
            if dir.ends_with("archive-cutout") {
                let cards = project.track("cards").expect("card track");
                let stamps = project.track("stamps").expect("stamp track");
                fn text_items(track: &Track) -> impl Iterator<Item = (&Item, &str)> {
                    track.items.iter().filter_map(|item| match &item.body {
                        ItemBody::Text(text) => Some((item, text.text.as_str())),
                        _ => None,
                    })
                }
                let mut words = text_items(cards);
                let mut tags = text_items(stamps);
                for (word, tag, picture) in [
                    ("Moon", "Archive 1", "pic-a"),
                    ("again", "Archive 2", "pic-b"),
                ] {
                    let (card, card_word) = words.next().expect("card word");
                    let (stamp, stamp_text) = tags.next().expect("archive stamp");
                    assert_eq!((card_word, stamp_text), (word, tag));
                    assert_eq!((stamp.start, stamp.end()), (card.start, card.end()));
                    assert!((card.duration - 0.7).abs() < 1e-9);
                    assert!(end - card.end() >= 1.0);
                    assert!(cards.items.iter().any(|item| {
                        item.start == card.start
                            && item.clip().is_some_and(|clip| clip.asset == picture)
                    }));
                }
                assert!(words.next().is_none() && tags.next().is_none());
            }
            let first = project.clone();
            apply(&workspace, &mut project, tmp.path(), &dir).unwrap();
            assert_eq!(project, first, "reapply changed {}", dir.display());
            if dir.ends_with("arcade") {
                let items = generated(&project).cloned().collect::<Vec<_>>();
                if let Some(previous) = &arcade_items {
                    assert_eq!(&items, previous);
                }
                arcade_items = Some(items);
            }
            if schema == 2 && dir.ends_with("editorial") {
                let stills = &project.main().items;
                assert_ne!(
                    stills[0].clip().unwrap().ken_burns,
                    stills[1].clip().unwrap().ken_burns
                );
            }
        }
    }

    #[test]
    fn manifest_reads_future_sections_before_capability_check() {
        let tmp = tempfile::tempdir().unwrap();
        write_pack(
            tmp.path(),
            "schema = 99\n[pack]\nname = 'Future'\nrequires = ['fx.future']\nfuture_key = true\n[future_renderer]\nchanged = true\n",
        );
        let header = manifest(tmp.path()).unwrap().unwrap();
        assert_eq!(header.name.as_deref(), Some("Future"));
        assert_eq!(
            load(tmp.path()).unwrap_err().to_string(),
            "This style needs a newer VeeCut (missing: fx.future)"
        );
    }

    #[test]
    fn capability_table_covers_every_effect_transition_and_native_device() {
        let has = |cap: String| assert!(CAPS.contains(&cap.as_str()), "CAPS lacks {cap}");
        let slug = |value: Value| value.as_str().unwrap().to_owned();
        for fx in crate::project::Fx::ALL {
            has(format!("fx.{}", slug(json!(fx))));
        }
        for kind in TransitionKind::ALL {
            has(format!("transition.{}", slug(json!(kind))));
        }
        // "blend" and "shape" stand for the ones before project format 5; a pack that uses a later
        // one, or a later text animation, names it.
        for blend in &crate::project::Blend::ALL[5..] {
            has(format!("blend.{}", slug(json!(blend))));
        }
        for shape in &crate::project::ShapeKind::ALL[3..] {
            has(format!("shape.{}", slug(json!(shape))));
        }
        for anim in &crate::project::Anim::ALL[9..] {
            has(format!("anim.{}", slug(json!(anim))));
        }
        // Presets and grade looks from before look packs need none; every later one does.
        let older = [
            TextPreset::Hook,
            TextPreset::Title,
            TextPreset::Card,
            TextPreset::LowerThird,
            TextPreset::Callout,
            TextPreset::Counter,
            TextPreset::Label,
            TextPreset::Quote,
            TextPreset::List,
            TextPreset::Kinetic,
            TextPreset::Cta,
            TextPreset::Keyword,
            TextPreset::Chapter,
            TextPreset::Shock,
            TextPreset::BlackCard,
            TextPreset::Mega,
        ];
        for preset in TextPreset::ALL.iter().filter(|p| !older.contains(p)) {
            has(match preset {
                TextPreset::Plain => "plain_text".into(),
                _ => format!("text.{}", slug(json!(preset))),
            });
        }
        let older = [
            TreatLook::Natural,
            TreatLook::Teal,
            TreatLook::Mono,
            TreatLook::Warm,
            TreatLook::Cold,
            TreatLook::Invert,
        ];
        for look in TreatLook::ALL.iter().filter(|l| !older.contains(l)) {
            has(format!("grade.{}", slug(json!(look))));
        }
    }

    #[test]
    fn every_capability_is_derived_from_what_the_pack_uses() {
        let tmp = tempfile::tempdir().unwrap();
        let mut text = String::from(
            r##"schema = 2
parts_only = true
[pack]
name = "Every capability"
[look.filter]
look = "golden"
[slots.pictures]
kind = "images"
[motions.rise]
keys = [{ t = 0 }]
[text.marker]
font = "Inter"
[[overlays]]
preset = "meter"
text = "HP"
[clips.grade]
look = "soft_mono"
pixelate = 0.012
[transitions]
kind = "pixelate"
duration = 0.4
[sound]
text = "kit:coin"
cut = "kit:blip"
music = "kit:chiptune"
[templates.beat]
span = 0.5
sound = { ref = ["kit:tonal_pop", "kit:shimmer", "kit:forest_night", "kit:heart_thud", "kit:breath_in", "kit:breath_out", "kit:twig_snap", "kit:calm"] }
[[templates.beat.layers]]
type = "shape"
kind = "rect"
fill = "#000000"
blend = "multiply"
motion = "rise"
[[templates.beat.layers]]
type = "adjust"
[[templates.beat.layers]]
type = "text"
text = "{word}"
"##,
        );
        // Effects, blends, shapes, text animations and transitions, one layer each.
        for cap in CAPS {
            text += "[[templates.beat.layers]]\n";
            text += &match cap.split_once('.') {
                Some(("fx", slug)) => {
                    format!("type = \"adjust\"\neffects = [{{ fx = \"{slug}\" }}]\n")
                }
                Some(("blend", slug)) => {
                    format!("type = \"shape\"\nkind = \"rect\"\nblend = \"{slug}\"\n")
                }
                Some(("shape", slug)) => format!("type = \"shape\"\nkind = \"{slug}\"\n"),
                Some(("anim", slug)) => {
                    format!("type = \"text\"\ntext = \"hi\"\nanim_out = \"{slug}\"\n")
                }
                Some(("transition", slug)) => format!(
                    "type = \"clip\"\nasset = \"{{pictures}}\"\ntransition = {{ kind = \"{slug}\", duration = 0.2 }}\n"
                ),
                _ => "type = \"adjust\"\n".into(),
            };
        }
        text += "[[triggers]]\non = \"keyword\"\nwords = \"content\"\nmin_word = 0.2\nevery = 2\nphase = 1\ntemplate = \"beat\"\n";
        write_pack(tmp.path(), &text);
        let mut pack = load(tmp.path()).unwrap();
        assert_eq!(pack.capabilities(), CAPS);
        assert_eq!(pack.undeclared_capabilities(), CAPS);
        pack.declare_capabilities();
        let manifest = pack.pack.as_ref().unwrap();
        assert_eq!(manifest.requires, CAPS);
        assert_eq!(manifest.name.as_deref(), Some("Every capability"));
        assert!(pack.undeclared_capabilities().is_empty());
    }

    #[test]
    fn crossfades_of_a_look_leave_every_clip_where_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("look");
        let pack = "schema = 1\n[transitions]\nkind = \"crossfade\"\nduration = 0.5\nevery = 2\n";
        write_pack(&skill, pack);
        let mut project = Project::new("test", VideoKind::Explainer, Canvas::vertical());
        let pic = asset("pic", AssetKind::Image, AssetRole::Image);
        project.assets.push(pic);
        for id in ["c1", "c2", "c3", "c4"] {
            project.main_mut().items.push(clip(id, "pic", 2.0));
        }
        project.normalize();
        apply(&ws(tmp.path()), &mut project, tmp.path(), &skill).unwrap();
        let items = &project.main().items;
        let starts: Vec<f64> = items.iter().map(|item| item.start).collect();
        assert_eq!(starts, [0.0, 2.0, 4.0, 6.0]);
        let fades: Vec<bool> = (items.iter().filter_map(Item::clip))
            .map(|clip| clip.transition.is_some())
            .collect();
        assert_eq!(fades, [false, false, true, false], "every second cut");
        assert_eq!(items[1].duration, 2.5, "it goes on under the next one");
    }

    #[test]
    fn captured_packs_declare_the_native_devices_they_use() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("look");
        write_pack(
            &skill,
            r##"
schema = 1
[clips.grade]
look = "soft_mono"
pixelate = 0.012
[transitions]
kind = "pixelate"
duration = 0.4
[[overlays]]
preset = "marker"
text = "Evidence"
[[overlays]]
preset = "meter"
text = "HP"
"##,
        );
        let mut project = Project::new("test", VideoKind::Explainer, Canvas::vertical());
        project
            .assets
            .push(asset("pic", AssetKind::Image, AssetRole::Image));
        project.main_mut().items.push(clip("c1", "pic", 2.0));
        project.main_mut().items.push(clip("c2", "pic", 2.0));
        apply(&ws(tmp.path()), &mut project, tmp.path(), &skill).unwrap();
        let captured = capture(&project);
        assert_eq!(
            captured.pack.as_ref().map(|pack| pack.requires.as_slice()),
            Some(
                &[
                    "text.marker",
                    "text.meter",
                    "grade.soft_mono",
                    "grade.pixelate",
                    "transition.pixelate",
                ]
                .map(String::from)[..]
            )
        );
        let saved = tmp.path().join("saved");
        write_pack(&saved, &toml::to_string_pretty(&captured).unwrap());
        assert!(load(&saved).unwrap().undeclared_capabilities().is_empty());
    }

    #[test]
    fn names_this_veecut_does_not_know_ask_for_a_newer_one() {
        let tmp = tempfile::tempdir().unwrap();
        for (body, name) in [
            (
                "[transitions]\nkind = \"sparkle\"\nduration = 0.4\n",
                "sparkle",
            ),
            ("sparkle = 1\n", "sparkle"),
            ("[text.sticker]\nfont = \"Inter\"\n", "sticker"),
            ("[[overlays]]\npreset = \"sticker\"\n", "sticker"),
            ("[look]\ngrain = 0.2\n", "grain"),
            ("[sound]\ntext = \"kit:thunder\"\n", "thunder"),
            (
                "[templates.t]\nspan = 1.0\n[[templates.t.layers]]\ntype = \"text\"\ntext = \"hi\"\nglitter = 1\n[[triggers]]\non = \"start\"\ntemplate = \"t\"\n",
                "glitter",
            ),
            (
                "[templates.t]\nspan = 1.0\n[[templates.t.layers]]\ntype = \"text\"\ntext = \"hi\"\npreset = \"sticker\"\n[[triggers]]\non = \"start\"\ntemplate = \"t\"\n",
                "sticker",
            ),
        ] {
            write_pack(tmp.path(), &format!("schema = 2\n{body}"));
            let err = load(tmp.path()).unwrap_err().to_string();
            assert!(
                err.contains(&format!("uses {name:?}")) && err.contains("may need a newer VeeCut"),
                "{err}"
            );
        }
        // Other mistakes keep their own message.
        write_pack(
            tmp.path(),
            "schema = 2\n[transitions]\nkind = \"dip\"\nduration = -1.0\n",
        );
        let err = load(tmp.path()).unwrap_err().to_string();
        assert!(
            err.contains("positive number of seconds") && !err.contains("newer VeeCut"),
            "{err}"
        );
    }

    #[test]
    fn unknown_tokens_and_malformed_colors_fail_at_load() {
        let tmp = tempfile::tempdir().unwrap();
        let text = include_str!("testdata/word-card.toml");
        write_pack(tmp.path(), &text.replace("{word}", "{missing}"));
        assert!(format!("{:#}", load(tmp.path()).unwrap_err()).contains("unknown token {missing}"));
        write_pack(tmp.path(), &text.replace("#39415C", "#ééé"));
        assert!(format!("{:#}", load(tmp.path()).unwrap_err()).contains("hexadecimal"));
    }

    #[test]
    fn data_only_rotated_word_cards_use_slots_and_inputs_in_one_undo_step() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("cards");
        write_pack(&skill, include_str!("testdata/word-card.toml"));
        let mut project = synthetic_speech();
        let initial = project.clone();
        let workspace = ws(tmp.path());
        workspace.save_project(tmp.path(), &project).unwrap();
        let input = ApplyInput {
            vars: BTreeMap::from([("ink".into(), "#CC4422".into())]),
            slots: BTreeMap::from([("title".into(), vec!["Index".into()])]),
        };
        let report = plan_report(&workspace, &project, tmp.path(), &skill, &input).unwrap();
        assert!((report.triggers[0].firings[1] - 1.7).abs() < 1e-9);
        assert_eq!(report.triggers[0].firings.len(), 3);
        assert_eq!(
            (report.triggers[0].firings[0], report.triggers[0].firings[2]),
            (0.5, 2.2)
        );
        assert_eq!(project, initial);
        let n = super::apply(&workspace, &mut project, tmp.path(), &skill, &input).unwrap();
        assert_eq!(n, report.ops);
        let generated: Vec<_> = generated(&project).collect();
        assert_eq!(generated.len(), 9);
        for (i, items) in generated.chunks_exact(3).enumerate() {
            assert!(matches!(items[0].body, ItemBody::Shape(_)));
            assert_eq!(items[0].motion.as_ref().unwrap().keys[0].rotate, -8.0);
            assert_eq!(
                items[1].clip().unwrap().asset,
                ["pic-a", "pic-b", "pic-a"][i]
            );
            let ItemBody::Text(t) = &items[2].body else {
                panic!("word card needs a word")
            };
            assert_eq!(
                t.text,
                ["Index: Moon (1)", "Index: 2026 (2)", "Index: again (3)"][i]
            );
            assert_eq!(t.style.color, Some(Color::rgb(0xCC, 0x44, 0x22)));
        }
        let style = project.style.as_ref().unwrap();
        assert_eq!(style.name, "cards");
        assert_eq!(style.vars, input.vars);
        assert_eq!(style.slots["pictures"], ["pic-a", "pic-b"]);
        workspace.save_project(tmp.path(), &project).unwrap();
        assert_eq!(workspace.undo(tmp.path()).unwrap(), initial);
    }

    #[test]
    fn picture_slots_cycle_when_exhausted_unless_the_pack_opts_out() {
        let tmp = tempfile::tempdir().unwrap();
        let project = synthetic_speech();
        let cx = ExpansionContext {
            project: &project,
            input: &ApplyInput::default(),
            beats: &[],
        };
        for (policy, expected) in [
            ("", &["pic-a", "pic-b", "pic-a"][..]),
            ("on_empty = \"skip\"", &["pic-a", "pic-b"][..]),
        ] {
            let raw =
                include_str!("testdata/word-card.toml").replace("on_empty = \"reuse\"", policy);
            write_pack(tmp.path(), &raw);
            let plan = expand(&load(tmp.path()).unwrap(), &cx).unwrap();
            let pictures: Vec<_> = plan
                .items
                .iter()
                .filter_map(|layer| layer.item.clip().map(|clip| clip.asset.as_str()))
                .collect();
            assert_eq!(pictures, expected, "{policy}");
        }
    }

    #[test]
    fn keyword_and_emphasis_require_a_content_word_with_enough_spoken_time() {
        use crate::project::{Caption, Word};

        let tmp = tempfile::tempdir().unwrap();
        write_pack(
            tmp.path(),
            r#"
schema = 2
[templates.card]
span = 0.6
[[templates.card.layers]]
type = "text"
text = "{word}"
[[triggers]]
on = "keyword"
template = "card"
[[triggers]]
on = "word"
words = "emphasis"
template = "card"
[[triggers]]
on = "keyword"
min_word = 0.35
template = "card"
"#,
        );
        let mut project = synthetic_speech();
        let captions = project.track_of_kind(TrackKind::Captions).unwrap();
        let words = [
            ("“BY,”", 0.0, 0.4),
            ("To", 0.5, 0.9),
            ("flash", 1.0, 1.2),
            ("Moon", 1.5, 1.75),
            ("landing", 2.0, 2.4),
        ]
        .into_iter()
        .map(|(text, start, end)| Word {
            text: text.into(),
            start,
            end,
            emphasis: true,
        })
        .collect();
        project.tracks[captions].items = vec![Item::new(
            "cap",
            0.0,
            2.4,
            ItemBody::Caption(Caption { words }),
        )];
        let plan = expand(
            &load(tmp.path()).unwrap(),
            &ExpansionContext {
                project: &project,
                input: &ApplyInput::default(),
                beats: &[],
            },
        )
        .unwrap();
        assert_eq!(plan.triggers[0].firings, [1.5, 2.0]);
        assert_eq!(plan.triggers[1].firings, [1.5, 2.0]);
        assert_eq!(plan.triggers[2].firings, [2.0]);
    }

    #[test]
    fn end_before_limits_shifted_firings_relative_to_project_end() {
        let tmp = tempfile::tempdir().unwrap();
        write_pack(
            tmp.path(),
            r#"
schema = 2
[templates.card]
span = 0.3
[[templates.card.layers]]
type = "adjust"
[[triggers]]
on = "interval"
seconds = 0.5
offset = 0.25
end_before = 1.25
template = "card"
[[triggers]]
on = "end"
offset = -1.0
end_before = 1.25
template = "card"
"#,
        );
        let plan = expand(
            &load(tmp.path()).unwrap(),
            &ExpansionContext {
                project: &synthetic_speech(),
                input: &ApplyInput::default(),
                beats: &[],
            },
        )
        .unwrap();
        assert_eq!(
            plan.triggers[0].firings,
            [0.25, 0.75, 1.25, 1.75, 2.25, 2.75]
        );
        assert!(plan.triggers[1].firings.is_empty());
    }

    #[test]
    fn word_tokens_trim_edges_without_changing_phrase_or_sentence_tokens() {
        let tmp = tempfile::tempdir().unwrap();
        write_pack(
            tmp.path(),
            r#"
schema = 2
[templates.words]
span = "word"
[[templates.words.layers]]
type = "text"
text = "{word} | {phrase} | {sentence}"
[[triggers]]
on = "word"
words = ["don't", "180-ton"]
template = "words"
"#,
        );
        let mut project = synthetic_speech();
        let ItemBody::Caption(caption) = &mut project.item_mut("cap-1").unwrap().body else {
            panic!("expected a caption");
        };
        caption.words[0].text = "“Don't,”".into();
        caption.words[1].text = "(180-ton).".into();
        apply(&ws(tmp.path()), &mut project, tmp.path(), tmp.path()).unwrap();
        let text: Vec<_> = generated(&project)
            .filter_map(|item| match &item.body {
                ItemBody::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            text,
            [
                "Don't | “Don't,” (180-ton). | Moon rose “Don't,” (180-ton).",
                "180-ton | “Don't,” (180-ton). | Moon rose “Don't,” (180-ton).",
            ]
        );
    }

    #[test]
    fn data_only_grade_covers_the_whole_project() {
        use crate::project::Fx;
        let tmp = tempfile::tempdir().unwrap();
        write_pack(tmp.path(), include_str!("testdata/dark-grade.toml"));
        let mut project = synthetic_speech();
        let end = project.duration();
        apply(&ws(tmp.path()), &mut project, tmp.path(), tmp.path()).unwrap();
        let items: Vec<_> = generated(&project).collect();
        assert_eq!(items.len(), 1);
        assert!(matches!(items[0].body, ItemBody::Adjust(_)));
        assert_eq!((items[0].start, items[0].end()), (0.0, end));
        assert_eq!(
            items[0].effects.iter().map(|e| e.fx).collect::<Vec<_>>(),
            [Fx::Tone, Fx::Grain]
        );
    }

    #[test]
    fn sound_cues_rotate_and_align_file_peaks_to_markers() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("look");
        write_pack(
            &skill,
            r#"
schema = 2
[templates.hit]
span = 0.3
sound = { ref = ["sounds/a.wav", "sounds/b.wav"], gain_db = -4 }
[[triggers]]
on = "marker"
template = "hit"
"#,
        );
        std::fs::create_dir(skill.join("sounds")).unwrap();
        for (name, peak) in [("a", 1000), ("b", 2000)] {
            let mut wav = hound::WavWriter::create(
                skill.join(format!("sounds/{name}.wav")),
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 10_000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )
            .unwrap();
            for i in 0..3000 {
                wav.write_sample(if i == peak { 30_000i16 } else { 0 })
                    .unwrap();
            }
            wav.finalize().unwrap();
        }
        let mut project = synthetic_speech();
        register_pack_media(&mut project, &skill);
        for at in [0.4, 1.1, 2.5] {
            ops::apply(
                &mut project,
                &Op::AddMarker {
                    at,
                    note: "Cue".into(),
                },
            )
            .unwrap();
        }
        apply(&ws(tmp.path()), &mut project, tmp.path(), &skill).unwrap();
        let items: Vec<_> = generated(&project).collect();
        assert_eq!(items.len(), 3);
        for (i, (item, target)) in items.iter().zip([0.4, 1.1, 2.5]).enumerate() {
            let clip = item.clip().unwrap();
            let a = project.asset(&clip.asset).unwrap();
            let (name, peak) = [("a.wav", 0.1), ("b.wav", 0.2), ("a.wav", 0.1)][i];
            assert!(a.path.ends_with(name));
            assert!((item.start + peak - clip.src_in - target).abs() < 1e-9);
            assert!((0.0..=1.0).contains(&clip.volume));
        }
    }

    #[test]
    fn trigger_report_covers_timeline_events_and_speech_filters() {
        let tmp = tempfile::tempdir().unwrap();
        let selectors: [(&str, &[f64]); 12] = [
            ("on = 'start'", &[0.0]),
            ("on = 'end'", &[4.0]),
            (
                "on = 'word'\nwords = 'rest'\nevery = 2\noffset = 0.1",
                &[1.0, 2.7],
            ),
            ("on = 'word'\nwords = 'numbers'", &[1.7]),
            ("on = 'word'\nwords = 'terms'", &[2.2]),
            (
                "on = 'keyword'\nwords = ['moon', '2026']\nlimit = 'sentence'",
                &[0.5],
            ),
            ("on = 'phrase'", &[0.5, 1.3, 2.2]),
            ("on = 'sentence'", &[0.5, 2.2]),
            ("on = 'cut'", &[2.0]),
            ("on = 'beat'", &[0.25, 1.25]),
            (
                "on = 'interval'\nseconds = 0.25\nmin_gap = 0.6\nmax = 3",
                &[0.0, 0.75, 1.5],
            ),
            ("on = 'marker'", &[0.8]),
        ];
        let mut raw = "schema = 2\n[slots.terms]\nkind = 'words'\n[templates.adjust]\nspan = 0.4\n[[templates.adjust.layers]]\ntype = 'adjust'\n".to_owned();
        use std::fmt::Write;
        for (selector, _) in selectors {
            writeln!(raw, "\n[[triggers]]\n{selector}\ntemplate = 'adjust'").unwrap();
        }
        write_pack(tmp.path(), &raw);
        let pack = load(tmp.path()).unwrap();
        let mut project = synthetic_speech();
        ops::apply(
            &mut project,
            &Op::AddMarker {
                at: 0.8,
                note: "Marked".into(),
            },
        )
        .unwrap();
        let input = ApplyInput {
            slots: BTreeMap::from([("terms".into(), vec!["again".into()])]),
            ..ApplyInput::default()
        };
        let plan = expand(
            &pack,
            &ExpansionContext {
                project: &project,
                input: &input,
                beats: &[0.25, 1.25],
            },
        )
        .unwrap();
        assert_eq!(plan.triggers.len(), selectors.len());
        for (report, (_, expected)) in plan.triggers.iter().zip(selectors) {
            assert_eq!(report.firings.len(), expected.len(), "{:?}", report.on);
            assert!(
                report
                    .firings
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 1e-9),
                "{report:?}"
            );
        }
        assert!((plan.items[1].item.start - 3.6).abs() < 1e-9);
        assert_eq!(plan.items[1].item.end(), 4.0);
    }

    #[test]
    fn trigger_phases_rotate_templates_across_successive_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let mut raw = "schema = 2\n[templates.adjust]\nspan = 0.1\n[[templates.adjust.layers]]\ntype = 'adjust'\n".to_owned();
        // Each rotating trigger shares the same gate, so the phases split one eligible stream.
        for selector in ["", "every = 2\nphase = 0", "every = 2\nphase = 1"] {
            raw.push_str(&format!(
                "\n[[triggers]]\non = 'word'\nwords = 'rest'\nmin_gap = 0.6\n{selector}\ntemplate = 'adjust'\n"
            ));
        }
        write_pack(tmp.path(), &raw);
        let pack = load(tmp.path()).unwrap();
        let project = synthetic_speech();
        let input = ApplyInput::default();
        let plan = expand(
            &pack,
            &ExpansionContext {
                project: &project,
                input: &input,
                beats: &[],
            },
        )
        .unwrap();
        let [all, even, odd] = [0, 1, 2].map(|i| plan.triggers[i].firings.clone());
        assert!(all.len() >= 2, "{all:?}");
        // Every eligible match fires exactly once across the two phases, alternating, and no
        // two firings of the rotation sit closer than the shared min_gap.
        assert_eq!(even, all.iter().copied().step_by(2).collect::<Vec<_>>());
        assert_eq!(
            odd,
            all.iter().copied().skip(1).step_by(2).collect::<Vec<_>>()
        );
        assert!(all.windows(2).all(|w| w[1] - w[0] >= 0.6 - 1e-9), "{all:?}");
        let bad = raw.replace("phase = 1", "phase = 2");
        write_pack(tmp.path(), &bad);
        assert!(format!("{:#}", load(tmp.path()).unwrap_err()).contains("phase below every"));
    }
}
