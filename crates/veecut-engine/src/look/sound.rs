//! Look sound placement.
use super::expand::ensure_track;
use super::manifest::contained_file;
use super::{LookPack, Workspace, set};
use crate::ops::Op;
use crate::project::{
    Asset, AssetKind, AssetRole, Clip, Item, ItemBody, Project, Track, TrackKind,
};
use crate::sfx;
use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SoundCue {
    #[serde(rename = "ref")]
    pub reference: Refs,
    #[serde(default)]
    pub gain_db: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Refs {
    One(String),
    Rotation(Vec<String>),
}

impl SoundCue {
    pub(super) fn refs(&self) -> &[String] {
        match &self.reference {
            Refs::One(spec) => std::slice::from_ref(spec),
            Refs::Rotation(specs) => specs,
        }
    }
}

#[derive(Debug)]
pub(super) struct TimedCue {
    pub at: f64,
    pub spec: String,
    pub gain_db: f32,
}

enum SoundRef {
    Kit(sfx::Sound),
    File(String),
}

fn parse_sound_ref(spec: &str) -> Result<SoundRef> {
    if let Some(id) = spec.strip_prefix("kit:") {
        if id.is_empty() {
            bail!("kit sound id is empty");
        }
        let sound: sfx::Sound = serde_json::from_value(serde_json::Value::String(id.to_string()))
            .with_context(|| format!("unknown kit sound {id:?}"))?;
        return Ok(SoundRef::Kit(sound));
    }
    if spec.is_empty() {
        bail!("sound ref is empty");
    }
    Ok(SoundRef::File(spec.to_string()))
}

pub(super) fn check_sound_ref(skill_dir: &Path, spec: &str) -> Result<()> {
    if let SoundRef::File(rel) = parse_sound_ref(spec)? {
        contained_file(skill_dir, &rel)?;
    }
    Ok(())
}

pub(super) fn sound_ops(
    ws: &Workspace,
    project: &Project,
    project_dir: &Path,
    skill_dir: &Path,
    pack: &LookPack,
    only: Option<&str>,
) -> Result<Vec<Op>> {
    let Some(sound) = &pack.sound else {
        return Ok(Vec::new());
    };
    let sfx = only.is_none_or(|section| section == "sfx");
    let music = only.is_none_or(|section| section == "music");
    if (!sfx || (sound.text.is_none() && sound.cut.is_none())) && (!music || sound.music.is_none())
    {
        return Ok(Vec::new());
    }
    let mut scratch = project.clone();
    let mut cues = Vec::new();
    if sfx && let Some(spec) = &sound.text {
        let times = text_starts(project);
        push_cues(
            ws,
            &mut scratch,
            project_dir,
            skill_dir,
            spec,
            &times,
            &mut cues,
        )?;
    }
    if sfx && let Some(spec) = &sound.cut {
        let times = cut_times(project);
        push_cues(
            ws,
            &mut scratch,
            project_dir,
            skill_dir,
            spec,
            &times,
            &mut cues,
        )?;
    }
    if !cues.is_empty() {
        sfx::place(ws, &mut scratch, project_dir, &cues, None)?;
    }
    mark_sound_items(project, &mut scratch, "look-sfx");
    if music && let Some(spec) = &sound.music {
        add_music(
            ws,
            &mut scratch,
            project_dir,
            skill_dir,
            spec,
            sound.music_db,
        )?;
    }
    mark_sound_items(project, &mut scratch, "look-music");
    Ok(audio_diff(project, &scratch))
}

fn mark_sound_items(before: &Project, after: &mut Project, prefix: &str) {
    for ti in 0..after.tracks.len() {
        for ii in 0..after.tracks[ti].items.len() {
            let item = &after.tracks[ti].items[ii];
            if before.item(&item.id).is_none() && !item.id.starts_with("look-") {
                after.tracks[ti].items[ii].id = after.new_id(prefix);
            }
        }
    }
}

fn text_starts(project: &Project) -> Vec<f64> {
    project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Text && !t.hidden)
        .flat_map(|t| t.items.iter())
        .filter(|i| matches!(i.body, ItemBody::Text(_)))
        .map(|i| i.start)
        .filter(|t| t.is_finite())
        .collect()
}

pub(super) fn cut_times(project: &Project) -> Vec<f64> {
    project
        .main()
        .items
        .iter()
        .skip(1)
        .filter(|i| i.clip().is_some())
        .map(|i| i.start)
        .filter(|t| t.is_finite())
        .collect()
}

fn push_cues(
    ws: &Workspace,
    scratch: &mut Project,
    project_dir: &Path,
    skill_dir: &Path,
    spec: &str,
    times: &[f64],
    cues: &mut Vec<sfx::Cue>,
) -> Result<()> {
    if times.is_empty() {
        return Ok(());
    }
    match parse_sound_ref(spec)? {
        SoundRef::Kit(sound) => {
            cues.extend(times.iter().map(|&at| sfx::Cue { at, sound }));
        }
        SoundRef::File(rel) => {
            let file = skill_dir.join(rel);
            let id = asset_for_file(ws, scratch, project_dir, &file, AssetRole::Sfx)?;
            let len = scratch.asset(&id).map(|a| a.duration).unwrap_or(0.0);
            let track = ensure_audio(scratch, "sfx", "Sound effects");
            let end = scratch.duration();
            for &at in times {
                let start = at.max(0.0);
                let duration = len.min(end - start);
                if duration >= 0.001 {
                    push_clip(
                        scratch, &track, &id, start, 0.0, duration, 1.0, false, 0.0, 0.0,
                    );
                }
            }
        }
    }
    Ok(())
}

fn add_music(
    ws: &Workspace,
    scratch: &mut Project,
    project_dir: &Path,
    skill_dir: &Path,
    spec: &str,
    music_db: Option<f32>,
) -> Result<()> {
    let file = match parse_sound_ref(spec)? {
        SoundRef::File(rel) => skill_dir.join(rel),
        SoundRef::Kit(sound) => sfx::kit(ws)?
            .into_iter()
            .find(|k| k.sound == sound)
            .map(|k| k.path)
            .with_context(|| format!("kit has no file for {sound:?}"))?,
    };
    let id = asset_for_file(ws, scratch, project_dir, &file, AssetRole::Music)?;
    let len = scratch.asset(&id).map(|a| a.duration).unwrap_or(0.0);
    let total = scratch.duration();
    if len < 1.0 || total <= 0.0 {
        return Ok(());
    }
    let volume = if let Some(db) = music_db {
        10f32.powf(db / 20.0).max(0.0)
    } else {
        let music_lufs = sfx::loudness(&file, None).unwrap_or(-14.0);
        sfx::bed_volume(sfx::DEFAULT_VOICE_LUFS, music_lufs, 11.0)
    };
    let track = ensure_audio(scratch, "music", "Music");
    let mut t = 0.0;
    let mut ids = Vec::new();
    while total - t > 0.05 {
        let piece = len.min(total - t);
        ids.push(push_clip(
            scratch, &track, &id, t, 0.0, piece, volume, false, 0.0, 0.0,
        ));
        t += piece;
    }
    if let Some(id) = ids.first()
        && let Some(clip) = scratch.item_mut(id).and_then(|i| i.clip_mut())
    {
        clip.fade_in = 1.5;
    }
    if let Some(id) = ids.last()
        && let Some(clip) = scratch.item_mut(id).and_then(|i| i.clip_mut())
    {
        clip.fade_out = 1.5;
    }
    Ok(())
}

pub(super) fn asset_for_file(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    file: &Path,
    role: AssetRole,
) -> Result<String> {
    let real = std::fs::canonicalize(file).ok();
    if let Some(existing) = project.assets.iter().find(|asset| {
        real.is_some() && std::fs::canonicalize(project.asset_path(project_dir, asset)).ok() == real
    }) {
        return Ok(existing.id.clone());
    }
    ws.add_asset(project, project_dir, file, role)
}

fn ensure_audio(project: &mut Project, id: &str, name: &str) -> String {
    if let Some(track) = project
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::Audio && (t.id == id || t.name == name))
    {
        return track.id.clone();
    }
    let id = if project.tracks.iter().any(|t| t.id == id) {
        project.new_id("track")
    } else {
        id.to_string()
    };
    project.tracks.push(Track {
        id: id.clone(),
        kind: TrackKind::Audio,
        name: name.into(),
        muted: false,
        hidden: false,
        locked: false,
        items: Vec::new(),
    });
    id
}

fn push_clip(
    project: &mut Project,
    track_id: &str,
    asset: &str,
    start: f64,
    src_in: f64,
    duration: f64,
    volume: f32,
    duck: bool,
    fade_in: f64,
    fade_out: f64,
) -> String {
    let id = project.new_id("clip");
    let mut clip = Clip::new(asset, src_in);
    clip.volume = volume;
    clip.duck = duck;
    clip.fade_in = fade_in;
    clip.fade_out = fade_out;
    let item = Item::new(id.clone(), start, duration, ItemBody::Clip(clip));
    if let Some(track) = project.tracks.iter_mut().find(|t| t.id == track_id) {
        track.items.push(item);
    }
    id
}

fn audio_diff(before: &Project, after: &Project) -> Vec<Op> {
    let mut ops = Vec::new();
    if before.assets != after.assets
        && let Ok(value) = serde_json::to_value(&after.assets)
    {
        ops.push(Op::Set {
            path: "/assets".into(),
            value,
        });
    }
    if before.sources != after.sources
        && let Ok(value) = serde_json::to_value(&after.sources)
    {
        ops.push(Op::Set {
            path: "/sources".into(),
            value,
        });
    }
    let shared = before.tracks.len().min(after.tracks.len());
    for i in 0..shared {
        if after.tracks[i].kind == TrackKind::Audio
            && before.tracks[i].items != after.tracks[i].items
            && let Ok(value) = serde_json::to_value(&after.tracks[i].items)
        {
            ops.push(Op::Set {
                path: format!("/tracks/{i}/items"),
                value,
            });
        }
    }
    for track in after.tracks.iter().skip(before.tracks.len()) {
        if let Ok(value) = serde_json::to_value(track) {
            ops.push(Op::Set {
                path: "/tracks/-".into(),
                value,
            });
        }
    }
    ops
}

pub(super) fn cue_ops(
    ws: &Workspace,
    project: &mut Project,
    project_dir: &Path,
    skill_dir: &Path,
    cues: Vec<TimedCue>,
    ops: &mut Vec<Op>,
) -> Result<()> {
    if cues.is_empty() {
        return Ok(());
    }
    let total = project.duration();
    let voice = voice_level(project, project_dir);
    let before_assets = project.assets.len();
    let before_sources = project.sources.len();
    let mut kit = None;
    let mut cue_info = HashMap::<String, (String, f64, f32, f32)>::new();
    let mut additions = Vec::with_capacity(cues.len());
    let mut serial = 0;
    for cue in cues {
        let (asset, transient, level, peak) = if let Some(info) = cue_info.get(&cue.spec) {
            info
        } else {
            let info = match parse_sound_ref(&cue.spec)? {
                SoundRef::Kit(sound) => {
                    if kit.is_none() {
                        kit = Some(sfx::kit(ws)?);
                    }
                    let k = kit
                        .as_ref()
                        .unwrap()
                        .iter()
                        .find(|k| k.sound == sound)
                        .context("sound kit has no requested cue")?;
                    let real = k.path.canonicalize()?;
                    let id = if let Some(a) = project.assets.iter().find(|a| {
                        let path = project.asset_path(project_dir, a);
                        path == k.path || path.canonicalize().is_ok_and(|p| p == real)
                    }) {
                        a.id.clone()
                    } else {
                        let id = project.new_id("asset");
                        let path =
                            if k.path.starts_with(&ws.root) && project_dir.starts_with(&ws.root) {
                                crate::workspace::relative(project_dir, &k.path)
                            } else {
                                std::path::absolute(&k.path)?
                            };
                        project.assets.push(Asset {
                            id: id.clone(),
                            path,
                            kind: AssetKind::Audio,
                            role: AssetRole::Sfx,
                            duration: k.duration,
                            width: 0,
                            height: 0,
                            fps: 0.0,
                            has_audio: true,
                        });
                        id
                    };
                    (id, k.transient, k.level, sfx::PEAK_DB)
                }
                SoundRef::File(rel) => {
                    let path = contained_file(skill_dir, &rel)?;
                    let id = asset_for_file(ws, project, project_dir, &path, AssetRole::Sfx)?;
                    ensure!(
                        project.asset(&id).is_some_and(|a| a.has_audio),
                        "{} contains no audio",
                        path.display()
                    );
                    let (transient, level, peak) = sound_peak(&path)?;
                    (id, transient, level, peak)
                }
            };
            cue_info.entry(cue.spec).or_insert(info)
        };
        let media = project.asset(asset).context("sound cue asset is missing")?;
        // A trigger exactly at end has its hit on the last in-range audio sample.
        let at = if cue.at >= total {
            (total - 1.0 / 48_000.0).max(0.0)
        } else {
            cue.at
        };
        let raw_start = at - transient;
        let src_in = (-raw_start).max(0.0);
        let start = raw_start.max(0.0);
        let duration = (media.duration - src_in).min(total - start);
        if duration <= 0.0 {
            continue;
        }
        let mut clip = Clip::new(asset, src_in);
        clip.volume = 10f32.powf((voice + cue.gain_db - level).min(-1.0 - peak) / 20.0);
        let id = loop {
            serial += 1;
            let id = format!("look-cue-{serial}");
            if project.asset(&id).is_none() && project.track(&id).is_none() {
                break id;
            }
        };
        additions.push(Item::new(id, start, duration, ItemBody::Clip(clip)));
    }
    if project.assets.len() != before_assets {
        ops.push(set("/assets", &project.assets)?);
    }
    if project.sources.len() != before_sources {
        ops.push(set("/sources", &project.sources)?);
    }
    if !additions.is_empty() {
        let track = ensure_track(project, ops, TrackKind::Audio, "Sound effects")?;
        ops.extend(additions.into_iter().map(|item| Op::AddItem {
            track: track.clone(),
            item,
        }));
    }
    Ok(())
}

/// How loud the first speech is, in LUFS.
pub(crate) fn voice_level(project: &Project, project_dir: &Path) -> f32 {
    // ponytail: measure the first audible source/voice excerpt, not a second full timeline mix.
    project
        .tracks
        .iter()
        .filter(|t| !t.muted)
        .flat_map(|t| &t.items)
        .find_map(|item| {
            let clip = item.clip().filter(|c| !c.muted && c.volume > 0.0)?;
            let a = project.asset(&clip.asset).filter(|a| {
                a.has_audio && matches!(a.role, AssetRole::Source | AssetRole::Voice)
            })?;
            let path = project.asset_path(project_dir, a);
            let end = clip.src_out(item.duration).min(clip.src_in + 10.0);
            sfx::loudness(&path, Some((clip.src_in, end)))
                .ok()
                .filter(|&db| db > -70.0)
                .map(|db| db + 20.0 * clip.volume.log10())
        })
        .unwrap_or(sfx::DEFAULT_VOICE_LUFS)
}

fn sound_peak(path: &Path) -> Result<(f64, f32, f32)> {
    let (samples, rate, channels) = if let Ok(mut reader) = hound::WavReader::open(path) {
        let spec = reader.spec();
        let samples = if spec.sample_format == hound::SampleFormat::Float {
            reader.samples::<f32>().collect::<Result<Vec<_>, _>>()?
        } else {
            let scale = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<Vec<_>, _>>()?
        };
        // Inspect every channel for the transient without losing anti-phase stereo in a downmix.
        (samples, spec.sample_rate, usize::from(spec.channels))
    } else {
        (crate::media::pcm_mono(path, 48_000, None)?, 48_000, 1)
    };
    ensure!(
        rate > 0 && channels > 0,
        "sound cue has an invalid sample rate or channel count"
    );
    let mut peak: Option<(usize, f32)> = None;
    for (i, &sample) in samples.iter().enumerate() {
        let level = sample.abs();
        if level.is_finite() && peak.is_none_or(|(_, p)| level > p) {
            peak = Some((i, level));
        }
    }
    let (i, peak) = peak
        .filter(|&(_, p)| p > 0.0)
        .context("sound cue has no nonzero samples")?;
    let half_window = (rate as usize / 40).saturating_mul(channels);
    let window = &samples[i.saturating_sub(half_window)
        ..i.saturating_add(half_window)
            .saturating_add(1)
            .min(samples.len())];
    let power = window
        .iter()
        .filter(|s| s.is_finite())
        .map(|s| s * s)
        .sum::<f32>()
        / window.len() as f32;
    Ok((
        (i / channels) as f64 / f64::from(rate),
        10.0 * power.log10(),
        20.0 * peak.log10(),
    ))
}
