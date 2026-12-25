//! What people hear: words read out loud, a clean or a changed voice, louder, quieter, silent, and
//! the sound saved alone.

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::{Edit, Report, Scene, clock, list, nothing, quote, sound};
use crate::ops::{self, Op};
use crate::project::{
    Asset, AssetRole, CaptionMode, Clip, Item, Project, TrackKind, VideoKind, VoiceFx,
};
use crate::recipes;
use crate::render;
use crate::speak::{self, Speak, Spoken};

pub(super) fn voice_over(edit: &mut Edit) -> Result<Report> {
    let text = edit.values.text("text").expect("required");
    let request = Speak {
        voice: reader(edit.scene, edit.values.text("voice"), &text),
        download: edit.values.choice("download") == "yes",
        ..Speak::new(text)
    };
    // A place for it is found before minutes are spent on it.
    voice_start(edit, 0.0)?;
    let spoken = speak::speak(&request, edit.progress, edit.stop)?;
    edit.gate()?;
    lay_voice(edit, &spoken, &request.text)
}

/// Who reads `text`: the voice that was asked for, else the one that speaks in the edit already.
/// Without either the one for the language.
pub(super) fn reader(scene: &Scene, asked: Option<String>, text: &str) -> Option<String> {
    asked.or_else(|| {
        let last = voice_overs(scene.project).last()?.clip()?;
        let file = scene
            .project
            .asset_path(scene.dir(), asset(scene.project, last)?);
        let name = speak::voice_of(&file)?;
        let able = speak::voices_for(text).into_iter();
        able.map(|voice| voice.name).find(|able| *able == name)
    })
}

/// The clips of the track that voice-overs are on.
fn voice_overs(p: &Project) -> impl Iterator<Item = &Item> {
    let voices = (p.tracks.iter()).find(|track| {
        track.kind == TrackKind::Audio && (track.id == "voice" || track.name == "Voice")
    });
    voices.into_iter().flat_map(|track| &track.items)
}

/// When a voice-over of `long` seconds begins: at the moment that was asked for, or from the
/// playhead on where no other voice-over plays. Without a camera the voice is the video, so one
/// more sentence comes after the last one.
fn voice_start(edit: &Edit, long: f64) -> Result<f64> {
    /// As long as somebody waits between two sentences.
    const BREATH: f64 = 0.3;
    let end = edit.length();
    let asked = edit.values.seconds("at");
    let mut at = asked.unwrap_or(edit.scene.at);
    let sounds = edit.p.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
    let voices = sounds.flat_map(|track| &track.items).filter(|item| {
        let clip = item.clip();
        clip.is_some_and(|clip| {
            asset(&edit.p, clip).is_some_and(|asset| voice(TrackKind::Audio, clip, asset))
        })
    });
    let last = voices.map(Item::end).reduce(f64::max);
    if let Some(last) = last.filter(|_| edit.p.main().items.is_empty())
        && asked.is_none_or(|at| at > end - 0.3)
    {
        return Ok(last + BREATH);
    }
    for other in voice_overs(&edit.p) {
        if other.start < at + long.max(0.1) && other.end() > at + 0.01 {
            if asked.is_some() {
                bail!(
                    "Another voice-over plays at {}, until {}. Choose a later time.",
                    clock(at),
                    clock(other.end())
                );
            }
            at = other.end() + 0.2;
        }
    }
    if at > end - 0.3 {
        bail!(
            "{} is past the end of the video, which is {} long.",
            clock(at),
            clock(end)
        );
    }
    Ok(at)
}

/// Puts a finished voice-over on the timeline and says what people should check.
pub(super) fn lay_voice(edit: &mut Edit, spoken: &Spoken, text: &str) -> Result<Report> {
    let at = voice_start(edit, spoken.seconds)?;
    let captions =
        edit.values.choice("captions") == "on" && edit.p.captions.mode != CaptionMode::Off;
    // What people say there now; the voice-over's own words join them below.
    let talks = edit.scene.said().is_some_and(|said| {
        let inside =
            |w: &crate::transcript::TranscriptWord| w.start < at + spoken.seconds && w.end > at;
        said.words.words.iter().any(inside)
    });
    let dir = edit.scene.dir();
    let id = speak::add_voice_over(edit.scene.ws, &mut edit.p, dir, spoken, Some(at), captions)?;
    let to = at + spoken.seconds;
    edit.changed.push(id);
    edit.look_at = Some(at);
    if to > edit.length() + 0.1 {
        edit.warnings.push(format!(
            "It goes on for {} after the picture ends.",
            super::seconds(to - edit.length())
        ));
    }
    if talks {
        edit.warnings.push(format!(
            "Somebody talks there too. Mute {} to {} to hear only the new voice.",
            clock(at),
            clock(to)
        ));
    }
    for line in spoken.review.iter().take(3) {
        edit.warnings.push(format!(
            "Listen to {}. VeeCut heard other words there.",
            quote(line, 60)
        ));
    }
    if let Some(credit) = spoken.voice.credit {
        edit.warnings.push(format!("{credit}."));
    }
    Ok((
        format!("{} says {}", spoken.voice.name, quote(text, 40)),
        Some(format!("{} to {}", clock(at), clock(to))),
    ))
}

fn asset<'p>(p: &'p Project, clip: &Clip) -> Option<&'p Asset> {
    p.asset(&clip.asset)
}

fn music_or_effect(asset: &Asset) -> bool {
    matches!(asset.role, AssetRole::Music | AssetRole::Sfx)
}

/// Whether a clip carries somebody's voice, muted or not.
fn voice(_: TrackKind, clip: &Clip, asset: &Asset) -> bool {
    asset.has_audio && !clip.duck && !music_or_effect(asset)
}

/// Whether a clip on such a track can be heard.
fn plays(kind: TrackKind, clip: &Clip) -> bool {
    matches!(kind, TrackKind::Main | TrackKind::Audio) || clip.heard
}

pub(super) fn effects(p: &Project) -> impl Iterator<Item = &Item> {
    let tracks = p.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
    tracks.flat_map(|track| &track.items).filter(|item| {
        item.clip()
            .and_then(|clip| asset(p, clip))
            .is_some_and(|asset| asset.role == AssetRole::Sfx)
    })
}

pub(super) fn clean(edit: &mut Edit) -> Result<Report> {
    let amount = match edit.values.choice("strength") {
        "soft" => 0.4,
        "strong" => 1.0,
        "off" => 0.0,
        _ => 0.7,
    };
    let chosen = edit.chosen(|kind, clip, asset| plays(kind, clip) && voice(kind, clip, asset));
    if chosen.ids.is_empty() {
        return nothing("There is no voice in this edit to clean.");
    }
    let ops = patches(edit, &chosen.ids, |clip| {
        (clip.clean != Some(amount)).then(|| json!({ "clean": amount }))
    });
    if ops.is_empty() {
        return nothing("The voice is cleaned like that already.");
    }
    ops::apply_all(&mut edit.p, &ops)?;
    let place = edit.place(&chosen);
    edit.look_at = Some(super::colors::start(edit, &chosen));
    Ok((
        if amount > 0.0 {
            "Cleaned the voice".into()
        } else {
            "The voice is as recorded again".into()
        },
        Some(place),
    ))
}

/// A patch for each clip that `change` has one for.
fn patches(
    edit: &Edit,
    ids: &[String],
    change: impl Fn(&Clip) -> Option<serde_json::Value>,
) -> Vec<Op> {
    ids.iter()
        .filter_map(|id| {
            let patch = change(edit.p.item(id)?.clip()?)?;
            Some(Op::Patch {
                item: id.clone(),
                patch,
            })
        })
        .collect()
}

/// The clips on every track that `fits`, cut at the ends of `part` when only that is meant.
fn heard(
    edit: &mut Edit,
    part: Option<(f64, f64)>,
    fits: impl Fn(TrackKind, &Clip, &Asset) -> bool,
) -> Result<Vec<String>> {
    let good = |p: &Project, kind: TrackKind, item: &Item| {
        item.clip().is_some_and(|clip| {
            asset(p, clip).is_some_and(|asset| plays(kind, clip) && fits(kind, clip, asset))
        })
    };
    let tracks: Vec<(String, TrackKind)> = (edit.p.tracks.iter())
        .map(|track| (track.id.clone(), track.kind))
        .collect();
    let mut ids = Vec::new();
    for (track, kind) in tracks {
        let items = &edit.p.track(&track).context("the track is gone")?.items;
        let touched = |item: &&Item| {
            good(&edit.p, kind, item)
                && part.is_none_or(|(from, to)| item.start < to && item.end() > from)
        };
        if !items.iter().any(|item| touched(&item)) {
            continue;
        }
        let found = match part {
            Some((from, to)) => edit.isolate(&track, from, to)?,
            None => items.iter().map(|item| item.id.clone()).collect(),
        };
        let p = &edit.p;
        ids.extend(
            found
                .into_iter()
                .filter(|id| p.item(id).is_some_and(|item| good(p, kind, item))),
        );
    }
    Ok(ids)
}

pub(super) fn effect(edit: &mut Edit) -> Result<Report> {
    let name = edit.values.choice("effect");
    let wanted: Option<VoiceFx> = match name {
        "none" => None,
        name => Some(serde_json::from_value(json!(name))?),
    };
    let part = edit.asked(true)?;
    let ids = heard(edit, part, voice)?;
    if ids.is_empty() {
        return nothing("Nobody can be heard there.");
    }
    let ops = patches(edit, &ids, |clip| {
        (clip.voice != wanted).then(|| json!({ "voice": wanted }))
    });
    if ops.is_empty() {
        return nothing(match wanted {
            None => "There is no voice effect to remove.",
            Some(_) => "The voice sounds like that already.",
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    edit.look_at = Some(part.map_or(edit.scene.at, |part| part.0));
    edit.changed = if part.is_some() { ids } else { Vec::new() };
    let label = list::choice_label("voice_effect", "effect", name);
    Ok((
        match wanted {
            None => "Took the voice effect off".into(),
            Some(_) => format!("{label} voice"),
        },
        Some(place(part)),
    ))
}

fn place(part: Option<(f64, f64)>) -> String {
    match part {
        Some((from, to)) => format!("{} to {}", clock(from), clock(to)),
        None => "the whole video".into(),
    }
}

/// The most a clip is turned up: 12 dB more is louder than people want and mostly noise.
const LOUDEST: f32 = 4.0;

pub(super) fn volume(edit: &mut Edit) -> Result<Report> {
    let louder = edit.values.choice("change") == "louder";
    let step = match edit.values.choice("strength") {
        "soft" => 3.0,
        "strong" => 10.0,
        _ => 6.0,
    };
    let of = edit.values.choice("of");
    let what = list::choice_label("volume", "of", of).to_lowercase();
    let beds: Vec<String> = sound::beds(&edit.p).map(|item| item.id.clone()).collect();
    let sounds: Vec<String> = effects(&edit.p).map(|item| item.id.clone()).collect();
    // The finished sound is brought to one loudness, so a voice with nothing beside it only gets
    // louder together with that.
    let alone = of == "voice" && beds.is_empty() && sounds.is_empty();
    let verb = if louder { "louder" } else { "quieter" };
    if of == "everything" || alone {
        let old = edit.p.audio.target_lufs;
        let by = step / 2.0;
        let new = (old + if louder { by } else { -by }).clamp(-30.0, -8.0);
        if (new - old).abs() < 0.05 {
            return nothing(format!("The video cannot get any {verb}."));
        }
        ops::apply(
            &mut edit.p,
            &Op::Set {
                path: "/audio/target_lufs".into(),
                value: json!(new),
            },
        )?;
        if new > -12.0 {
            edit.warnings
                .push("TikTok, YouTube and Facebook turn very loud videos down again.".into());
        }
        edit.look_at = Some(edit.scene.at);
        return Ok((format!("Made the video {verb}"), Some(String::new())));
    }
    let ids = match of {
        "music" => beds,
        "sounds" => sounds,
        _ => heard(edit, None, voice)?,
    };
    if ids.is_empty() {
        return nothing(match of {
            "music" => "There is no music in this edit.",
            "sounds" => "There are no sound effects in this edit.",
            _ => "Nobody can be heard in this edit.",
        });
    }
    let by = 10f32.powf(if louder { step } else { -step } / 20.0);
    let ops = patches(edit, &ids, |clip| {
        let new = (clip.volume * by).min(LOUDEST.max(clip.volume));
        let new = (new * 1000.0).round() / 1000.0;
        ((new - clip.volume).abs() > 0.001).then(|| json!({ "volume": new }))
    });
    if ops.is_empty() {
        return nothing(format!("The {what} cannot get any {verb}."));
    }
    ops::apply_all(&mut edit.p, &ops)?;
    edit.look_at = Some(edit.scene.at);
    Ok((format!("Made the {what} {verb}"), Some(String::new())))
}

/// The clips to turn on again when nobody says which: the silent ones on the sound tracks, and the
/// silent pictures unless something else is there to be heard instead: a song, or a voice on its
/// own track.
fn silenced(p: &Project) -> Vec<String> {
    let clips = || {
        let all = p.tracks.iter().flat_map(|track| {
            let clips = track
                .items
                .iter()
                .filter_map(|item| Some((item, item.clip()?)));
            clips.map(|(item, clip)| (track.kind, item, clip))
        });
        all.filter(|(kind, _, clip)| plays(*kind, clip))
            .filter(|(.., clip)| asset(p, clip).is_some_and(|asset| asset.has_audio))
    };
    let kind = matches!(
        p.kind,
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
    );
    let song = kind && recipes::music(p).is_some();
    let instead = |item: &Item| {
        clips().any(|(kind, other, clip)| {
            let voice = asset(p, clip).is_some_and(|asset| voice(kind, clip, asset));
            let meets = other.start < item.end() - 0.05 && other.end() > item.start + 0.05;
            kind == TrackKind::Audio && voice && meets
        })
    };
    let silent = clips().filter(|(.., clip)| clip.muted || clip.volume <= 0.0);
    let back =
        silent.filter(|(kind, item, _)| *kind == TrackKind::Audio || !song && !instead(item));
    back.map(|(_, item, _)| item.id.clone()).collect()
}

pub(super) fn mute(edit: &mut Edit) -> Result<Report> {
    let on = edit.values.choice("sound") == "on";
    let of = edit.values.choice("of");
    let part = edit.asked(false)?;
    let any = part.is_none() && matches!(edit.values.given("of"), None | Some("everything"));
    let back = match on && any {
        true => silenced(&edit.p),
        false => Vec::new(),
    };
    // Nobody who turns the sound on wants to look for the track that is off.
    let of = if back.is_empty() { of } else { "everything" };
    let ids = match back.is_empty() {
        false => back,
        true => heard(edit, part, |kind, clip, asset| {
            asset.has_audio
                && match of {
                    "music" => asset.role == AssetRole::Music,
                    "sounds" => asset.role == AssetRole::Sfx,
                    "voice" => voice(kind, clip, asset),
                    "everything" => true,
                    _ => kind != TrackKind::Audio,
                }
        })?,
    };
    if ids.is_empty() {
        return nothing(match of {
            "music" => "There is no music there.",
            "sounds" => "There are no sound effects there.",
            _ => "There is no sound there.",
        });
    }
    let ops = patches(edit, &ids, |clip| {
        if on && clip.volume <= 0.0 {
            return Some(json!({ "muted": false, "volume": 1.0 }));
        }
        (clip.muted == on).then(|| json!({ "muted": !on }))
    });
    if ops.is_empty() {
        return nothing(if on {
            "The sound is on already."
        } else {
            "That is muted already."
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    edit.look_at = Some(part.map_or(edit.scene.at, |part| part.0));
    edit.changed = if part.is_some() { ids } else { Vec::new() };
    let silent = !edit.p.tracks.iter().any(|track| {
        !track.muted
            && track.items.iter().any(|item| {
                item.clip().is_some_and(|clip| {
                    let sounds = asset(&edit.p, clip).is_some_and(|asset| asset.has_audio);
                    sounds && plays(track.kind, clip) && !clip.muted && clip.volume > 0.0
                })
            })
    });
    if silent && !on {
        edit.warnings.push("Nothing can be heard now.".into());
    }
    let what = match of {
        "everything" => "everything".to_string(),
        of => format!(
            "the {}",
            list::choice_label("mute", "of", of).to_lowercase()
        )
        .replace("the the", "the"),
    };
    Ok((
        if on {
            format!("Turned the sound of {what} on")
        } else {
            format!("Muted {what}")
        },
        Some(place(part)),
    ))
}

pub(super) fn save(edit: &mut Edit) -> Result<Report> {
    let ws = edit.scene.ws;
    let dir = edit.scene.dir();
    let slug = dir.file_name().unwrap_or_default().to_string_lossy();
    let name = format!("{slug}-sound.{}", edit.values.choice("format"));
    std::fs::create_dir_all(ws.outbox()).context("making the folder for finished files")?;
    (edit.progress)("Saving the sound");
    let stop = edit.stop;
    let saved = render::export_sound(
        &edit.p,
        dir,
        &ws.outbox().join(&name),
        None,
        true,
        &mut |_| !stop.is_stopped(),
    );
    edit.gate()?;
    saved?;
    Ok(("Saved the sound".into(), Some(format!("outbox/{name}"))))
}
