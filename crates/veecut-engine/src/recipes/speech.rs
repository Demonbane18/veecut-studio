//! Recipes driven by speech: talking heads (short and long), screen tutorials, podcasts, long
//! videos cut into clips, and faceless explainers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::finding::{self, Share};
use super::{
    EditRequest, Job, Recording, SAMPLE_RATE, add_captions, audio_track, choose, edges,
    faces_found, hear, hook, hook_from, lay_main, music_bed, pcm, place_audio, place_broll,
    scenery, speaker, text_sfx,
};
use crate::analyze::{self, CutReason, Watched};
use crate::fix::Fix;
use crate::graphics;
use crate::media;
use crate::ops::{self, Op};
use crate::project::{
    Anim, AssetKind, AssetRole, Canvas, CaptionMode, CaptionStyle, Color, Fit, Item, KenBurns,
    Point, Project, TextPreset, TextStyle, Turn, VideoKind, Zoom,
};
use crate::transcribe;
use crate::transcript::Transcript;

/// Herk Edit Kit's camera for talking heads: alternate wide and punched-in framing, switching
/// at cuts and phrase boundaries, falling back to word gaps before `max_shot` (its measured
/// reels: shots 1.1-1.4 s on average, none over about 2.8 s). Long-form uses slower numbers.
pub(super) fn punch_ins(project: &mut Project, transcript: &Transcript, camera: Camera) {
    let asset = transcript.asset.as_str();
    let mut gaps = Vec::new();
    for pair in transcript.words.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let phrase_end =
            a.text.ends_with([',', '.', ';', ':', '?', '!']) || b.start - a.end >= 0.12;
        if b.start < a.end {
            continue;
        }
        let ta = project.source_to_timeline(asset, a.end);
        let tb = project.source_to_timeline(asset, b.start);
        if let (Some(ta), Some(tb)) = (ta, tb)
            && (0.0..0.6).contains(&(tb - ta))
        {
            gaps.push(((ta + tb) / 2.0, phrase_end));
        }
    }
    punch_between(project, &gaps, camera);
    // A whole picture between soft sides has nobody to go closer to.
    let clips = project.main_mut().items.iter_mut();
    for clip in clips.filter_map(|item| item.clip_mut()) {
        if clip.fit == Fit::Contain {
            clip.zooms.clear();
        }
    }
}

/// How often a talking head's framing changes, in seconds, and how far a punch-in goes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Camera {
    pub min_shot: f64,
    pub target: f64,
    pub max_shot: f64,
    pub scale: f32,
}

impl Camera {
    pub(crate) fn for_kind(kind: VideoKind) -> Self {
        let (min_shot, target, max_shot, scale) = match kind {
            VideoKind::TalkingHeadLong => (4.0, 7.0, 10.0, 1.10),
            VideoKind::Podcast => (5.0, 8.0, 12.0, 1.08),
            _ => (1.2, 2.0, 2.8, 1.15),
        };
        Camera {
            min_shot,
            target,
            max_shot,
            scale,
        }
    }
}

/// [`punch_ins`] from the pauses between words on the timeline: each one's middle, and whether a
/// phrase ends there. The clips' own cuts count as well.
pub(crate) fn punch_between(project: &mut Project, gaps: &[(f64, bool)], camera: Camera) {
    let Camera {
        min_shot,
        target,
        max_shot,
        scale,
    } = camera;
    let mut points: Vec<(f64, bool, bool)> = project
        .main()
        .items
        .iter()
        .skip(1)
        .map(|i| (i.start, true, true))
        .chain(gaps.iter().map(|&(t, phrase_end)| (t, false, phrase_end)))
        .collect();
    points.sort_by(|x, y| x.0.total_cmp(&y.0));
    let end = project.duration();
    let (mut punched, mut shot_start) = (false, 0.0);
    let mut intervals = Vec::new();
    for (i, &(t, is_cut, phrase_end)) in points.iter().enumerate() {
        let len = t - shot_start;
        if len <= 0.05 {
            continue;
        }
        let next = points.get(i + 1).map(|p| p.0).unwrap_or(end);
        let change = if is_cut {
            len >= min_shot * 0.5
        } else if phrase_end {
            let next_phrase = points[i + 1..]
                .iter()
                .find(|p| p.1 || p.2)
                .map(|p| p.0)
                .unwrap_or(end);
            len >= target || (len >= min_shot && next_phrase - shot_start > max_shot)
        } else {
            len >= min_shot && next - shot_start > max_shot
        };
        if change {
            if punched {
                intervals.push((shot_start, t));
            }
            punched = !punched;
            shot_start = t;
        }
    }
    if punched {
        intervals.push((shot_start, end));
    }
    for item in &mut project.main_mut().items {
        let (s, e, dur) = (item.start, item.end(), item.duration);
        let Some(clip) = item.clip_mut() else {
            continue;
        };
        for &(a, b) in &intervals {
            let (from, to) = (a.max(s), b.min(e));
            if to - from > 0.1 {
                let at = from - s;
                clip.zooms.push(Zoom {
                    at,
                    duration: (to - from).min(dur - at),
                    scale,
                    focus: None,
                    ease: 0.0,
                });
            }
        }
    }
}

pub(super) fn source_video(job: &Job) -> Result<PathBuf> {
    job.req
        .sources
        .first()
        .cloned()
        .or_else(|| job.ws.newest_inbox_video())
        .context("There is no recording to edit yet.")
}

/// Probes a recording the edit shows, before anything is transcribed or saved, so one that
/// cannot work costs nothing: it must be a video and, when `speech`, have sound to transcribe.
fn recording(path: &Path, speech: bool) -> Result<media::MediaInfo> {
    let info = media::probe(path)?;
    if info.kind != AssetKind::Video {
        bail!("{} is not a video", path.display());
    }
    if speech && !info.has_audio {
        bail!(
            "{} has no audio to transcribe; pass a recording with sound",
            path.display()
        );
    }
    Ok(info)
}

/// Recorders can keep the microphone apart from the computer's sound. Only the first track is
/// used, so a person whose voice is on another one has to know.
fn note_tracks(job: &mut Job, source: &Path, info: &media::MediaInfo) {
    if info.audio_tracks > 1 {
        job.report.review.push(format!(
            "{} has {} sound tracks, and VeeCut uses the first. If your voice is on another one, save the recording with one track and make the first cut again.",
            source.file_name().unwrap_or_default().to_string_lossy(),
            info.audio_tracks
        ));
    }
}

pub(super) fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['_', '.'], " ")
}

pub(super) fn note_reviews(job: &mut Job, removed: &[analyze::Removal]) {
    // One doubled word is not worth a trip into the video.
    let worth = |r: &&analyze::Removal| r.review && r.reason != CutReason::Stutter;
    for r in removed.iter().filter(worth) {
        let at = super::clock(r.start);
        let line = match r.again.map(super::clock).filter(|again| *again != at) {
            Some(again) => format!(
                "This may be said twice, at {at} of the recording and at {again} of the recording: \"{}\". Listen to both, and cut the one you like less.",
                shortened(&r.text)
            ),
            None => format!(
                "This may be a mistake, at {at} of the recording: \"{}\". Listen to it and to what comes after, and cut only what is said twice.",
                shortened(&r.text)
            ),
        };
        if !job.report.review.contains(&line) {
            job.report.review.push(line);
        }
    }
}

/// The first words of a line that would fill the list.
fn shortened(text: &str) -> String {
    const WORDS: usize = 16;
    let mut words = text.split_whitespace();
    let first: Vec<&str> = words.by_ref().take(WORDS).collect();
    match words.next() {
        Some(_) => first.join(" ") + "…",
        None => text.to_owned(),
    }
}

pub(super) fn cut_summary(job: &mut Job, removed: &[analyze::Removal], before: f64, after: f64) {
    let applied = removed.iter().filter(|r| !r.review);
    let (mut pauses, mut mistakes) = (0, 0);
    for r in applied {
        match r.reason {
            CutReason::Silence => pauses += 1,
            _ => mistakes += 1,
        }
    }
    job.report.summary.push(format!(
        "Cut {} and {}: {before:.1}s to {after:.1}s",
        super::count(pauses, "pause"),
        super::count(mistakes, "mistake")
    ));
}

fn add_hook(
    job: &mut Job,
    project: &mut Project,
    transcript: &Transcript,
    face: Option<Point>,
) -> Result<()> {
    let picked = job
        .req
        .hook
        .clone()
        .map(|text| (text, 3.0))
        .or_else(|| hook_from(transcript));
    if let Some((text, _)) = picked {
        hook(project, &text, 3.0, face)?;
        if job.req.hook.is_none() {
            job.report.review.push(format!(
                "VeeCut chose \"{}\" as the opening title. Check that it works.",
                text.replace('*', "")
            ));
        }
    }
    // Without one nothing is wrong: `actions::suggest` offers a title.
    Ok(())
}

/// Talking head (short or long) and screen tutorials. Several recordings follow each other, each
/// cut by its own words.
pub(super) fn talking_head(job: &mut Job, progress: &mut dyn FnMut(&str)) -> Result<()> {
    let kind = job.req.kind;
    let mut sources = job.req.sources.clone();
    if sources.is_empty() {
        sources.push(source_video(job)?);
    }
    let infos = (sources.iter())
        .map(|source| recording(source, true))
        .collect::<Result<Vec<_>>>()?;
    let name = job.name();
    let canvas = job.canvas(infos[0].fps);
    let (dir, mut p) = job.start(&name, canvas)?;
    let (mut transcripts, mut removed) = (Vec::new(), Vec::new());
    let (mut before, mut face, mut silent) = (0.0, None, None);
    for (source, info) in sources.iter().zip(&infos) {
        note_tracks(job, source, info);
        let src = job.ws.add_asset(&mut p, &dir, source, AssetRole::Source)?;
        let samples = pcm(&p, &dir, &src)?;
        // Screen recordings have no face to find.
        let eyes: &[PathBuf] = match kind {
            VideoKind::Tutorial => &[],
            _ => std::slice::from_ref(source),
        };
        let (heard, mut seen) = while_looking(eyes, &job.cancel, || {
            job.transcript(&dir, &p, &src, &samples, progress)
        });
        let transcript = match heard {
            Err(error) if sources.len() > 1 && error.is::<transcribe::NoSpeech>() => {
                let name = source.file_name().unwrap_or_default().to_string_lossy();
                job.report
                    .review
                    .push(format!("Nobody talks in {name}, so it is not in the edit."));
                silent = Some(error);
                continue;
            }
            transcript => transcript?,
        };
        progress("Planning cuts");
        let mut plan = analyze::plan_cuts(&transcript, &samples, SAMPLE_RATE, &job.cut_settings());
        note_reviews(job, &plan.removed);
        if kind == VideoKind::Tutorial {
            lay_tutorial(&mut p, &src, &plan, &transcript)?;
        } else {
            edges::settle(source, &transcript, &mut plan.keep);
            if let Some(Ok(seen)) = seen.first() {
                edges::off_shots(source, &transcript, &seen.cuts(), &mut plan.keep);
            }
            lay_main(&mut p, &src, &plan.keep)?;
            // Framing: keep the face in a cover crop and at the center of punch-ins, and track it
            // so captions stay off the eyes, mouth and chin.
            progress("Finding the face");
            let noted = (seen.pop().expect("one for each recording")).and_then(|seen| {
                speaker::note_people(&mut p, &src, source, &seen, &transcript.words, WHOLE)
            });
            face = face.or(faces_found(job, &p, &src, noted));
        }
        before += info.duration;
        removed.extend(plan.removed);
        transcripts.push(transcript);
    }
    let Some(first) = transcripts.first() else {
        return Err(silent.expect("a recording without a transcript"));
    };
    cut_summary(job, &removed, before, p.duration());
    set_focus(&mut p, face);
    show_speaker(job, &mut p)?;
    let punch = |own: &mut Project, transcript: &Transcript| match kind {
        VideoKind::TalkingHeadShort | VideoKind::TalkingHeadLong => {
            punch_ins(own, transcript, Camera::for_kind(kind))
        }
        _ => {}
    };
    for transcript in &transcripts {
        // Each recording by its own words and cuts.
        let mut own = p.clone();
        own.main_mut().items.retain(|item| {
            item.clip()
                .is_some_and(|clip| clip.asset == transcript.asset)
        });
        own.normalize();
        punch(&mut own, transcript);
        for item in &own.main().items {
            if let (Some(clip), Some(punched)) = (
                p.item_mut(&item.id).and_then(|item| item.clip_mut()),
                item.clip(),
            ) {
                clip.zooms.clone_from(&punched.zooms);
            }
        }
    }
    let mut captioned = Vec::new();
    if p.captions.mode != CaptionMode::Off {
        progress("Looking for captions in the picture");
        let own = transcripts.iter().filter(|t| shows_captions(&p, &dir, t));
        captioned.extend(own.map(|t| t.asset.clone()));
        if captioned.len() == transcripts.len() {
            p.captions.mode = CaptionMode::Off;
        }
        if !captioned.is_empty() {
            job.report.summary.push(
                "Added no captions where the recording has its own. Say \"add captions\" for VeeCut's"
                    .into(),
            );
        }
    }
    if kind == VideoKind::Tutorial && p.captions.mode != CaptionMode::Off {
        // The screen is the content: plain captions low in the frame. They lie on small dark letters
        // on white, so their outline is wide.
        p.captions.mode = CaptionMode::Highlight;
        p.captions.stroke = p.captions.stroke.max(0.18);
        p.captions.position = 0.88;
        p.captions.uppercase = false;
        p.captions.max_words = 10;
        p.captions.max_chars = 42;
    }
    if kind == VideoKind::TalkingHeadShort && (job.req.hook.is_some() || job.style.hook()) {
        add_hook(job, &mut p, first, face)?;
    }
    if kind == VideoKind::Tutorial {
        progress("Looking for room for the captions");
        let made = super::writing::make_room(&mut p, &dir)?;
        job.report.summary.extend(made.map(String::from));
    }
    place_broll(job, &dir, &mut p, &transcripts)?;
    transcripts.retain(|t| !captioned.contains(&t.asset));
    add_captions(job, &mut p, &transcripts)?;
    music_bed(job, &dir, &mut p, true)?;
    text_sfx(job, &dir, &mut p)?;
    job.finish(&dir, &mut p, progress)
}

/// Whether the recording of `t` has captions in its picture, and the edit shows them.
fn shows_captions(p: &Project, dir: &Path, t: &Transcript) -> bool {
    let Some(asset) = p.asset(&t.asset) else {
        return false;
    };
    let of_it = |item: &&Item| item.clip().is_some_and(|clip| clip.asset == t.asset);
    let cut_off = |item: &Item| super::cuts_much(p, item);
    !p.main().items.iter().filter(of_it).any(cut_off)
        && super::writing::has_captions(&p.asset_path(dir, asset), &t.words).unwrap_or(false)
}

/// A recording from one end to the other.
const WHOLE: (f64, f64) = (0.0, f64::INFINITY);

/// Looks through `recordings` for people while `listen` hears what they say: the two do not need
/// each other, and each takes a while.
fn while_looking<T>(
    recordings: &[PathBuf],
    stop: &crate::generate::Stop,
    listen: impl FnOnce() -> T,
) -> (T, Vec<Result<Watched>>) {
    std::thread::scope(|scope| {
        let look = |file: &PathBuf| speaker::look(file, WHOLE, stop);
        let eyes = scope.spawn(move || recordings.iter().map(look).collect());
        (listen(), eyes.join().expect("looking does not panic"))
    })
}

/// Aims each part of a cropped video at the one who speaks in it.
fn show_speaker(job: &mut Job, p: &mut Project) -> Result<()> {
    let unsure = speaker::follow(p, &[])?;
    job.report.review.extend(speaker::unsure_note(&unsure));
    Ok(())
}

/// Tutorials keep long silent stretches (typing, loading) but play them fast and muted, with
/// a small speed label, instead of cutting what the viewer needs to see.
fn lay_tutorial(
    p: &mut Project,
    src: &str,
    plan: &analyze::CutPlan,
    transcript: &Transcript,
) -> Result<()> {
    let mut segments: Vec<(f64, f64, f64)> = plan.keep.iter().map(|&(a, b)| (a, b, 1.0)).collect();
    for r in plan
        .removed
        .iter()
        .filter(|r| r.reason == CutReason::Silence && !r.review)
    {
        // Transcript words win over an audio-only silence estimate, even in an old cut plan.
        if transcript
            .words
            .iter()
            .any(|w| w.start < r.end && w.end > r.start)
        {
            segments.push((r.start, r.end, 1.0));
            continue;
        }
        let len = r.end - r.start - 0.4;
        if len >= 2.0 {
            let speed = (len / 1.5).clamp(2.0, 8.0).round();
            segments.push((r.start + 0.2, r.end - 0.2, speed));
        }
    }
    segments.sort_by(|a, b| a.0.total_cmp(&b.0));
    segments.dedup_by(|next, last| {
        let joins = next.2 == last.2 && next.0 - last.1 < 1e-6;
        if joins {
            last.1 = next.1;
        }
        joins
    });
    lay_main(
        p,
        src,
        &segments.iter().map(|&(a, b, _)| (a, b)).collect::<Vec<_>>(),
    )?;
    let fast: Vec<(String, f64, f64)> = p
        .main()
        .items
        .iter()
        .filter_map(|item| {
            let clip = item.clip().filter(|clip| clip.asset == src)?;
            let seg = segments
                .iter()
                .find(|s| (s.0 - clip.src_in).abs() < 1e-6 && s.2 > 1.0)?;
            Some((item.id.clone(), seg.2, seg.1 - seg.0))
        })
        .collect();
    for (id, speed, src_len) in fast {
        ops::apply(
            p,
            &Op::Patch {
                item: id.clone(),
                patch: serde_json::json!({ "speed": speed, "duration": src_len / speed, "muted": true }),
            },
        )?;
        let item = p.item(&id).context("sped-up clip vanished")?;
        let (start, duration) = (item.start, item.duration);
        ops::apply(
            p,
            &Op::AddText {
                text: format!("{speed}{SPEED_LABEL}"),
                start,
                duration,
                preset: TextPreset::Label,
                position: Some(speed_place(&p.canvas)),
                style: Some(speed_label()),
                anim_in: Some(Anim::Fade),
                anim_out: Some(Anim::Fade),
                track: None,
            },
        )?;
    }
    Ok(())
}

/// Where "8× SPEED" stands: at the top, since a label among the captions would send all of them
/// there.
pub(crate) fn speed_place(canvas: &Canvas) -> Point {
    Point::new(0.5, graphics::safe_area(canvas).y + 0.03)
}

/// What stands behind the number there.
pub(crate) const SPEED_LABEL: &str = "× SPEED";

/// How "8× SPEED" looks over a stretch that runs fast.
pub(crate) fn speed_label() -> TextStyle {
    TextStyle {
        color: Some(Color::WHITE),
        ..TextStyle::unboxed()
    }
}

/// 100 Hz loudness envelope in dB (floored at -70). Decibels make a microphone's quiet bleed
/// of the other speaker count almost as much as its own speaker, so two microphones that hear
/// different people loudest still line up on the shared pattern of speech and silence.
fn envelope(samples: &[f32]) -> Vec<f32> {
    let hop = (SAMPLE_RATE / 100) as usize;
    samples
        .chunks(hop)
        .map(|c| {
            (10.0 * (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32 + 1e-9).log10())
                .max(-70.0)
        })
        .collect()
}

/// Most cameras a podcast takes.
pub(super) const CAMERAS: usize = 4;

/// How alike two recordings of the same thing sound. Two talks that only sound alike stay under
/// [`UNLIKE`].
const ALIKE: f32 = 0.8;
const UNLIKE: f32 = 0.65;

/// Whether two recordings hear the same thing: their loudness rises and falls together.
pub(super) fn in_sync(reference: &[f32], other: &[f32]) -> bool {
    sync(reference, other).1 > ALIKE
}

/// Seconds to add to a time in `reference` to get the same moment in `other`, and how alike the two
/// sound there, up to 1. First they are taken to begin within 10 s of each other; when they do not
/// sound alike then, one of them may have begun much later.
fn sync(reference: &[f32], other: &[f32]) -> (f64, f32) {
    let (a, b) = (envelope(reference), envelope(other));
    let near = best_lag(&a[..a.len().min(6000)], &b, -1000, 1000);
    let mut found = (near, alike(&a, &b, near));
    if found.1 <= ALIKE {
        let tenths = |v: &[f32]| -> Vec<f32> {
            v.chunks(10)
                .map(|c| c.iter().sum::<f32>() / c.len() as f32)
                .collect()
        };
        // They share at least half a minute, among the first 20.
        let (few_a, few_b) = (tenths(&a), tenths(&b));
        let few_a = &few_a[..few_a.len().min(12_000)];
        let far = best_lag(
            few_a,
            &few_b,
            300 - few_a.len() as i64,
            few_b.len() as i64 - 300,
        );
        let far = best_lag(&a, &b, far * 10 - 15, far * 10 + 15);
        let sounds = alike(&a, &b, far);
        if sounds > ALIKE {
            found = (far, sounds);
        }
    }
    (found.0 as f64 / 100.0, found.1)
}

/// The lag of `b` behind `a` at which their loudness rises and falls together the most, 0 when
/// there is none to try.
fn best_lag(a: &[f32], b: &[f32], from: i64, to: i64) -> i64 {
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    let (ma, mb) = (mean(a), mean(b));
    let mut best = (f32::MIN, 0);
    for lag in from..=to {
        let (skip_a, skip_b) = ((-lag).max(0) as usize, lag.max(0) as usize);
        let pairs = a.iter().skip(skip_a).zip(b.iter().skip(skip_b));
        let sum: f32 = pairs.map(|(x, y)| (x - ma) * (y - mb)).sum();
        if sum > best.0 {
            best = (sum, lag);
        }
    }
    best.1
}

/// How much two envelopes rise and fall together where both have something, up to 1.
fn alike(a: &[f32], b: &[f32], lag: i64) -> f32 {
    let (skip_a, skip_b) = ((-lag).max(0) as usize, lag.max(0) as usize);
    let pairs: Vec<(f32, f32)> = (a.iter().skip(skip_a).copied())
        .zip(b.iter().skip(skip_b).copied())
        .collect();
    let n = pairs.len().max(1) as f32;
    let (ma, mb) = pairs
        .iter()
        .fold((0.0, 0.0), |m, p| (m.0 + p.0 / n, m.1 + p.1 / n));
    let (mut both, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in pairs {
        both += (x - ma) * (y - mb);
        aa += (x - ma) * (x - ma);
        bb += (y - mb) * (y - mb);
    }
    both / (aa * bb).sqrt().max(f32::MIN_POSITIVE)
}

/// The recordings of an edit that are cameras of one talk, each with its [`sync`] offset from
/// the sound people hear. Empty when there are fewer than two.
pub(crate) fn line_up(p: &Project, dir: &Path) -> Result<Vec<(String, f64)>> {
    let recordings: Vec<&str> = (p.assets.iter())
        .filter(|asset| asset.role == AssetRole::Source)
        .filter(|asset| asset.kind == AssetKind::Video && asset.has_audio)
        .map(|asset| asset.id.as_str())
        .collect();
    let speakers = super::speakers(p);
    let Some(talk) = speakers
        .first()
        .filter(|_| (2..=CAMERAS).contains(&recordings.len()))
    else {
        return Ok(Vec::new());
    };
    let sound = pcm(p, dir, &talk.id)?;
    let mut found = Vec::new();
    for id in recordings {
        let own = pcm(p, dir, id)?;
        let (offset, sounds) = sync(&sound, &own);
        if sounds > ALIKE {
            found.push((id.to_string(), offset));
        }
    }
    found.truncate(if found.len() < 2 { 0 } else { CAMERAS });
    Ok(found)
}

/// Podcasts and interviews. One camera: natural cuts and gentle punch-ins. Two to four cameras:
/// they are synced by sound and the edit cuts to whoever is talking (see [`change_cameras`]), while the
/// audio stays on one continuous voice track.
pub(super) fn podcast(job: &mut Job, progress: &mut dyn FnMut(&str)) -> Result<()> {
    let mut sources = job.req.sources.clone();
    if sources.is_empty() {
        sources.push(source_video(job)?);
    }
    // Every camera is a picture; the voice, else the first camera, is what gets transcribed.
    let voice = job.req.voice.as_deref();
    let infos = sources
        .iter()
        .enumerate()
        .map(|(k, s)| recording(s, k == 0 && voice.is_none()))
        .collect::<Result<Vec<_>>>()?;
    if let Some(voice) = voice
        && !media::probe(voice)?.has_audio
    {
        bail!(
            "{} has no audio to transcribe; pass a recording with sound",
            voice.display()
        );
    }
    let first = &infos[0];
    let name = job.name();
    let canvas = job.canvas(first.fps);
    let (dir, mut p) = job.start(&name, canvas)?;
    let mut cams = Vec::new();
    for s in &sources {
        cams.push(job.ws.add_asset(&mut p, &dir, s, AssetRole::Source)?);
    }
    let speech_file = job.req.voice.clone().unwrap_or_else(|| sources[0].clone());
    let multi = cams.len() > 1 && cams.iter().all(|c| p.asset(c).is_some_and(|a| a.has_audio));
    let speech = if multi || job.req.voice.is_some() {
        job.ws
            .add_asset(&mut p, &dir, &speech_file, AssetRole::Voice)?
    } else {
        cams[0].clone()
    };
    let speech_pcm = pcm(&p, &dir, &speech)?;
    let (heard, seen) = while_looking(&sources, &job.cancel, || {
        job.transcript(&dir, &p, &speech, &speech_pcm, progress)
    });
    let transcript = heard?;
    progress("Planning cuts");
    let mut plan = analyze::plan_cuts(&transcript, &speech_pcm, SAMPLE_RATE, &job.cut_settings());
    note_reviews(job, &plan.removed);

    if !multi {
        edges::settle(&sources[0], &transcript, &mut plan.keep);
        if let Some(Ok(seen)) = seen.first() {
            edges::off_shots(&sources[0], &transcript, &seen.cuts(), &mut plan.keep);
        }
        lay_main(&mut p, &cams[0], &plan.keep)?;
        if speech != cams[0] {
            mute_main(&mut p)?;
            lay_voice(&mut p, &speech, &plan.keep)?;
        }
        let noted = seen
            .into_iter()
            .next()
            .expect("one camera")
            .and_then(|seen| {
                speaker::note_people(
                    &mut p,
                    &cams[0],
                    &sources[0],
                    &seen,
                    &transcript.words,
                    WHOLE,
                )
            });
        let face = faces_found(job, &p, &cams[0], noted);
        set_focus(&mut p, face);
        show_speaker(job, &mut p)?;
        punch_ins(&mut p, &transcript, Camera::for_kind(VideoKind::Podcast));
        job.report
            .summary
            .push("One camera: natural cuts with gentle zooms".into());
    } else {
        progress("Syncing cameras");
        let mut offsets = Vec::new();
        let mut tracks = Vec::new();
        for (k, cam) in cams.iter().enumerate() {
            let cam_pcm = pcm(&p, &dir, cam)?;
            let (off, sounds) = sync(&speech_pcm, &cam_pcm);
            if sounds < UNLIKE {
                job.report.review.push(format!(
                    "{} does not sound like the same talk as {}. Check that they are in step, or leave one out.",
                    choose::file_name(&sources[k]),
                    choose::file_name(&speech_file)
                ));
            }
            // The camera's own microphone, aligned to the speech timeline. While it was not
            // recording it says nothing about who speaks, so it hears what everybody hears.
            let shift = (off * SAMPLE_RATE as f64).round() as i64;
            let own = |i: usize| cam_pcm.get(usize::try_from(i as i64 + shift).ok()?);
            tracks.push(
                (speech_pcm.iter().enumerate())
                    .map(|(i, talk)| *own(i).unwrap_or(talk))
                    .collect::<Vec<f32>>(),
            );
            offsets.push(off);
        }
        let turns = change_cameras(job, &mut p, &cams, &offsets, seen, &tracks, &transcript)?;
        // When each camera was recording, in seconds of the talk.
        let on: Vec<(f64, f64)> = (cams.iter().zip(&offsets))
            .filter_map(|(cam, off)| Some((-off, p.asset(cam)?.duration - off)))
            .collect();
        let filmed = speaker::filmed(&plan.keep, &on);
        let long = |parts: &[(f64, f64)]| parts.iter().map(|(a, b)| b - a).sum::<f64>();
        if filmed.is_empty() {
            bail!("No camera was recording during this talk. Check that they belong together.");
        }
        if long(&plan.keep) - long(&filmed) > 1.0 {
            job.report.review.push(format!(
                "No camera was recording during {:.0} seconds of the talk, so they are left out.",
                long(&plan.keep) - long(&filmed)
            ));
        }
        let last = on.iter().map(|on| on.1).fold(0.0, f64::max);
        if voice.is_none() && last - on[0].1 > 5.0 {
            job.report.review.push(format!(
                "The sound comes from the first camera, which stopped {:.0} seconds before another one. Put the longer one first to keep the end.",
                last - on[0].1
            ));
        }
        let pieces = camera_shots(&filmed, &turns, cams.len());
        let mut pieces = speaker::recorded(pieces, &on, &transcript.words);
        pieces.retain(|(a, b, _)| b - a > 0.1);
        // The voice goes with the pictures to the frame.
        let mut heard: Vec<(f64, f64)> = Vec::new();
        for &(a, b, _) in &pieces {
            match heard.last_mut().filter(|last| (a - last.1).abs() < 1e-6) {
                Some(last) => last.1 = b,
                None => heard.push((a, b)),
            }
        }
        let ops: Vec<Op> = pieces
            .iter()
            .map(|&(a, b, k)| Op::AddClip {
                asset: cams[k].clone(),
                track: Some("main".into()),
                start: None,
                index: None,
                src_in: (a + offsets[k]).max(0.0),
                duration: Some(b - a),
                frame: None,
                volume: None,
                duck: None,
            })
            .collect();
        ops::apply_all(&mut p, &ops)?;
        mute_main(&mut p)?;
        lay_voice(&mut p, &speech, &heard)?;
        aim_cameras(&mut p);
    }
    cut_summary(job, &plan.removed, first.duration, p.duration());
    place_broll(job, &dir, &mut p, std::slice::from_ref(&transcript))?;
    add_captions(job, &mut p, std::slice::from_ref(&transcript))?;
    music_bed(job, &dir, &mut p, true)?;
    text_sfx(job, &dir, &mut p)?;
    job.finish(&dir, &mut p, progress)
}

/// Which camera is on from when, in seconds of the talk: whoever speaks, by the microphones when
/// each has its own, else by the mouths. Without either the cameras take turns. The report says
/// which it was, and the project keeps what is known of each camera.
fn change_cameras(
    job: &mut Job,
    p: &mut Project,
    cams: &[String],
    offsets: &[f64],
    seen: Vec<Result<Watched>>,
    tracks: &[Vec<f32>],
    transcript: &Transcript,
) -> Result<Vec<(f64, usize)>> {
    let length = tracks[0].len() as f64 / SAMPLE_RATE as f64;
    let words = &transcript.words;
    let seen: Vec<Watched> = seen.into_iter().map(Result::unwrap_or_default).collect();
    let angles: Vec<speaker::Angle> = (seen.iter().zip(offsets))
        .map(|(seen, &offset)| speaker::Angle { seen, offset })
        .collect();
    let (loudest, apart) = analyze::speaker_turns(tracks, SAMPLE_RATE, 2.0);
    let ends = loudest.iter().skip(1).map(|turn| turn.0).chain([length]);
    let by_sound: Vec<(f64, f64, usize)> = (loudest.iter().zip(ends))
        .map(|(&(from, who), to)| (from, to, who))
        .collect();
    let mut lined_up = format!("Lined up {} cameras by their sound", cams.len());
    // Where one microphone hears everybody, none is louder for the one who speaks.
    let (shots, speaks) = if apart >= 0.4 {
        lined_up.push_str(", and show whoever speaks");
        (loudest, by_sound)
    } else if let Some(speakers) = speaker::speakers(&angles, words, length) {
        lined_up.push_str(", and show whoever speaks, by their mouths");
        let turns = speakers.turns.iter();
        let known = turns.filter_map(|&(from, to, who)| Some((from, to, who?)));
        (speakers.shots(words, cams.len()), known.collect())
    } else {
        lined_up.push_str(", and change between them where sentences end");
        job.report.review.push(
            "VeeCut could not tell who speaks, so the cameras take turns. Say “show the other camera here” where it is the wrong one."
                .into(),
        );
        let turns = speaker::in_turns(words, (0.0, length), speaker::RHYTHM, cams.len(), 0);
        (turns, Vec::new())
    };
    job.report.summary.push(lined_up);
    for (k, cam) in cams.iter().enumerate() {
        let own = speaks.iter().filter(|turn| turn.2 == k);
        let turns = own.map(|&(from, to, _)| Turn {
            from: from + offsets[k],
            to: to + offsets[k],
            ..Turn::default()
        });
        let known = crate::project::Camera {
            offset: Some(offsets[k]),
            turns: turns.collect(),
        };
        let noted = speaker::note(p, cam, seen[k].largest(), known);
        faces_found(job, p, cam, noted);
    }
    Ok(shots)
}

/// Aims every clip at the face its camera is for, where the canvas cuts something off.
fn aim_cameras(p: &mut Project) {
    let faces = p.faces.clone();
    let cropped: Vec<bool> = (p.main().items.iter())
        .map(|item| (item.clip()).is_some_and(|clip| speaker::cropped(p, &clip.asset)))
        .collect();
    for (item, cropped) in p.main_mut().items.iter_mut().zip(cropped) {
        if let Some(clip) = item.clip_mut().filter(|_| cropped) {
            clip.focus = faces
                .get(&clip.asset)
                .and_then(|track| analyze::focus(track));
        }
    }
}

/// (start, end, camera) in source seconds: who speaks in each kept stretch. Next to a cut the
/// camera changes with the cut, not a moment before or after it.
fn camera_shots(
    keep: &[(f64, f64)],
    turns: &[(f64, usize)],
    cameras: usize,
) -> Vec<(f64, f64, usize)> {
    let close = analyze::MIN_PIECE;
    let speaker_at = |t: f64| {
        let turn = turns.iter().rev().find(|(start, _)| *start <= t);
        turn.map_or(0, |&(_, speaker)| speaker.min(cameras - 1))
    };
    let mut shots = Vec::new();
    for &(from, to) in keep {
        let mut start = from;
        for &(at, _) in turns {
            if at - from >= close && to - at >= close {
                shots.push((start, at, speaker_at(start + close)));
                start = at;
            }
        }
        shots.push((start, to, speaker_at(start + close)));
    }
    shots
}

/// Points every main-track clip's framing and punch-ins at the face.
pub(super) fn set_focus(p: &mut Project, face: Option<Point>) {
    let Some(f) = face else { return };
    for item in &mut p.main_mut().items {
        if let Some(c) = item.clip_mut() {
            c.focus = Some(f);
        }
    }
}

fn mute_main(p: &mut Project) -> Result<()> {
    let ops: Vec<Op> = p
        .main()
        .items
        .iter()
        .map(|i| Op::Patch {
            item: i.id.clone(),
            patch: serde_json::json!({ "muted": true }),
        })
        .collect();
    ops::apply_all(p, &ops)?;
    Ok(())
}

/// The cuts in a narration. One that VeeCut spoke from a script stays whole: it has no mistakes,
/// and its pauses are meant.
pub(super) fn narration_cuts(
    job: &Job,
    p: &Project,
    transcript: &Transcript,
    samples: &[f32],
) -> Result<analyze::CutPlan> {
    if job.req.script.is_some() {
        let voice = p
            .asset(&transcript.asset)
            .context("the narration is gone")?;
        return Ok(analyze::CutPlan {
            keep: vec![(0.0, voice.duration)],
            removed: Vec::new(),
        });
    }
    Ok(analyze::plan_cuts(
        transcript,
        samples,
        SAMPLE_RATE,
        &job.cut_settings(),
    ))
}

/// The voice as back-to-back clips on a "Voice" audio track, matching the main track's cuts.
pub(super) fn lay_voice(p: &mut Project, voice: &str, keeps: &[(f64, f64)]) -> Result<()> {
    let track = audio_track(p, "voice", "Voice")?;
    let mut t = 0.0;
    for &(a, b) in keeps.iter().filter(|(a, b)| b - a > 0.1) {
        place_audio(p, &track, voice, t, a, b - a, 1.0, false)?;
        t += b - a;
    }
    Ok(())
}

/// A long recording cut into short vertical clips around its strongest self-contained moments.
pub(super) fn clips(job: &mut Job, progress: &mut dyn FnMut(&str)) -> Result<()> {
    let source = source_video(job)?;
    let info = recording(&source, true)?;
    note_tracks(job, &source, &info);
    let of_all = job.report.review.clone();
    let base = job.name();
    let canvas = job.canvas(info.fps);

    // All outputs share one transcript.
    job.gate()?;
    let samples = media::pcm_mono(&source, SAMPLE_RATE, None)?;
    let recording = Recording {
        file: &source,
        duration: info.duration,
        samples: &samples,
    };
    let opts = job.transcribe_options()?;
    let recordings = std::slice::from_ref(&source);
    let (heard, mut seen) = while_looking(recordings, &job.cancel, || {
        hear(job.ws, &recording, "source", &opts, &job.cancel, progress)
    });
    let (transcript, seen) = (heard?, seen.remove(0));
    let plan = analyze::plan_cuts(&transcript, &samples, SAMPLE_RATE, &job.cut_settings());
    let said = match &job.req.about {
        Some(about) => transcript.about(about)?,
        None => Vec::new(),
    };
    let wanted = job.req.clips.max(1);
    // With the breath around it a clip still is under a minute.
    let moments = analyze::highlights(&transcript, &plan.keep, 20.0, 59.0, wanted, &said);
    if moments.is_empty() {
        bail!(
            "found no self-contained moment between 20 and 60 seconds; is the recording long enough?"
        );
    }
    if moments.len() < wanted {
        match &job.req.about {
            Some(about) => job.report.review.push(format!(
                "Only {} about {about:?}, so there are no more clips.",
                match moments.len() {
                    1 => "one part of the recording is".into(),
                    n => format!("{n} parts of the recording are"),
                }
            )),
            None => job.report.summary.push(format!(
                "Made {}: no other part makes sense by itself",
                super::count(moments.len(), "clip")
            )),
        }
    }
    for (n, m) in moments.iter().enumerate() {
        progress(&format!(
            "Clip {} of {}: {:.0}-{:.0}s, \"{}\"",
            n + 1,
            moments.len(),
            m.start,
            m.end,
            m.title
        ));
        let since = job.report.mark();
        let (dir, mut p) = job.start(&format!("{base} clip {}", n + 1), canvas.clone())?;
        let src = job.ws.add_asset(&mut p, &dir, &source, AssetRole::Source)?;
        let mut t = transcript.clone();
        t.asset = src.clone();
        t.words.retain(|w| w.start >= m.start && w.end <= m.end);
        t.save(&dir.join("transcript.json"))?;
        let mut keep = moment(&plan, &transcript, m);
        edges::settle(&source, &transcript, &mut keep);
        if let Ok(seen) = &seen {
            edges::off_shots(&source, &transcript, &seen.cuts(), &mut keep);
        }
        lay_main(&mut p, &src, &keep)?;
        let name = format!("Clip {}", n + 1);
        job.report.summary.push(format!(
            "{name}: {} ({:.0} s), {}",
            m.title,
            p.duration(),
            m.reason
        ));
        // A little more than the clip, for when somebody makes it longer.
        let around = (m.start - 20.0, m.end + 20.0);
        let noted = match &seen {
            Ok(seen) => {
                speaker::note_people(&mut p, &src, &source, seen, &transcript.words, around)
            }
            Err(error) => Err(anyhow::anyhow!("{error:#}")),
        };
        let face = faces_found(job, &p, &src, noted);
        set_focus(&mut p, face);
        show_speaker(job, &mut p)?;
        punch_ins(&mut p, &t, Camera::for_kind(VideoKind::Clips));
        add_hook(job, &mut p, &t, face)?;
        place_broll(job, &dir, &mut p, std::slice::from_ref(&t))?;
        add_captions(job, &mut p, std::slice::from_ref(&t))?;
        music_bed(job, &dir, &mut p, true)?;
        text_sfx(job, &dir, &mut p)?;
        job.finish(&dir, &mut p, progress)?;
        job.report.tell(&name, &of_all, since);
    }
    Ok(())
}

/// What a clip of the moment `m` plays: from a breath before its first word until the last one has
/// rung out, without anything of the words around them.
fn moment(plan: &analyze::CutPlan, t: &Transcript, m: &analyze::Highlight) -> Vec<(f64, f64)> {
    let before = t.words.iter().filter(|word| word.start < m.start - 1e-6);
    let before = before.map(|word| word.end).fold(0.0, f64::max);
    let after = t.words.iter().map(|word| word.start);
    let after = after.filter(|start| *start > m.end - 1e-6);
    let after = after.reduce(f64::min).unwrap_or(t.duration);
    let from = (m.start - 0.12).max((before + m.start) / 2.0).min(m.start);
    let to = (m.end + 0.35).min((m.end + after) / 2.0).max(m.end);
    let mut keep = plan.keep_within(from, to);
    // The pauses at both ends are cut for the talk around the clip.
    if let Some(first) = keep.first_mut().filter(|first| first.0 <= m.start + 0.01) {
        first.0 = from;
    }
    if let Some(last) = keep.last_mut().filter(|last| last.1 >= m.end - 0.01) {
        last.1 = to;
    }
    keep
}

/// Faceless explainer: narration on a voice track, one visual per sentence (images drift with a
/// slow push, videos play muted), captions as the main text, a ducked music bed.
/// The narration of an explainer, and what is seen meanwhile. Bad files are refused before there is
/// a project that could become the default.
fn narration(req: &EditRequest) -> Result<(PathBuf, Vec<PathBuf>)> {
    let mut visuals: Vec<PathBuf> = Vec::new();
    let mut voice = req.voice.clone();
    let mut first_video = None;
    for s in &req.sources {
        let info = media::probe(s)?;
        if info.kind == AssetKind::Audio && voice.is_none() {
            voice = Some(s.clone());
        } else if info.kind != AssetKind::Audio {
            if info.kind == AssetKind::Video && first_video.is_none() {
                first_video = Some(s.clone());
            }
            visuals.push(s.clone());
        }
    }
    if voice.is_none() {
        voice = first_video;
        if !req.broll.is_empty() {
            visuals.retain(|path| Some(path) != voice.as_ref());
        }
    }
    visuals.extend(req.broll.iter().cloned());
    let voice = voice.context("an explainer needs a narration")?;
    if req.picture_style.is_some() {
        visuals.retain(|path| path != &voice);
    }
    if !media::probe(&voice)?.has_audio {
        bail!(
            "{} has no sound, so there is no narration.",
            voice.display()
        );
    }
    for visual in &visuals {
        if media::probe(visual)?.kind == AssetKind::Audio {
            bail!(
                "visual {} has no picture; pass an image or video",
                visual.display()
            );
        }
    }
    Ok((voice, visuals))
}

pub(super) fn explainer(job: &mut Job, progress: &mut dyn FnMut(&str)) -> Result<()> {
    let (voice, visuals) = narration(job.req)?;
    let synced_picture =
        visuals.len() == 1 && visuals[0] == voice && media::probe(&voice)?.kind == AssetKind::Video;
    let name = job.name();
    let canvas = job.canvas(30.0);
    let (dir, mut p) = job.start(&name, canvas)?;
    let voice_id = job.ws.add_asset(&mut p, &dir, &voice, AssetRole::Voice)?;
    let mut visual_ids = Vec::new();
    for v in &visuals {
        visual_ids.push(job.ws.add_asset(&mut p, &dir, v, AssetRole::Source)?);
    }
    let samples = pcm(&p, &dir, &voice_id)?;
    let transcript = job.transcript(&dir, &p, &voice_id, &samples, progress)?;
    let plan = narration_cuts(job, &p, &transcript, &samples)?;
    note_reviews(job, &plan.removed);
    lay_voice(&mut p, &voice_id, &plan.keep)?;
    let total = plan
        .keep
        .iter()
        .map(|(a, b)| b - a)
        .filter(|l| *l > 0.1)
        .sum::<f64>();
    let to_timeline = |src_t: f64| -> Option<f64> {
        let mut t = 0.0;
        for &(a, b) in plan.keep.iter().filter(|(a, b)| b - a > 0.1) {
            if src_t >= a && src_t < b {
                return Some(t + src_t - a);
            }
            t += b - a;
        }
        None
    };
    // Without generation, keep the original merged-shot rhythm.
    let mut starts = vec![0.0];
    for s in transcript.sentences().iter().skip(1) {
        if let Some(t) = to_timeline(s.start)
            && t - starts.last().copied().unwrap_or(0.0) >= 1.5
            && total - t >= 1.0
        {
            starts.push(t);
        }
    }
    let shots: Vec<(f64, f64)> = starts
        .iter()
        .enumerate()
        .map(|(i, &s)| (s, starts.get(i + 1).copied().unwrap_or(total)))
        .collect();
    let said = finding::timeline(&transcript, &p);
    let find = job.req.find && !synced_picture;
    if job.req.picture_style.is_none() {
        explainer_picture_style(&mut p, &said, total, !visual_ids.is_empty() && !find)?;
    }
    if job.req.picture_style.is_some() {
        let sentences =
            super::documentary::timeline_sentences(&transcript, &transcript.placed_words(&p), true);
        let lines: Vec<_> = sentences
            .iter()
            .enumerate()
            .map(|(i, (start, _, text))| crate::generate::PictureLine {
                text,
                start: if i == 0 { 0.0 } else { *start },
                end: sentences.get(i + 1).map_or(total, |s| s.0),
            })
            .collect();
        let supplied = visual_ids.len().min(lines.len());
        let mut slots: Vec<_> = visual_ids
            .iter()
            .take(supplied)
            .cloned()
            .map(Some)
            .collect();
        let topic = lines.first().map_or("", |line| line.text);
        slots.extend(job.pictures(&dir, &mut p, &lines[supplied..], topic, progress)?);
        // A failed line keeps the large caption on a slate; later pictures keep their own times.
        let all = !slots.is_empty() && slots.iter().all(Option::is_some);
        explainer_picture_style(&mut p, &said, total, all)?;
        for (index, (line, slot)) in lines.iter().zip(&slots).enumerate() {
            if let Some(id) = slot {
                lay_explainer_visuals(
                    &mut p,
                    std::slice::from_ref(id),
                    &[(line.start, line.end)],
                    job.req.motion,
                    Some((index, "broll")),
                )?;
            }
        }
        let used: Vec<_> = slots.into_iter().flatten().collect();
        check_visuals(job, explainer_visual_reviews(&p, &used, used.len()));
        if lines.is_empty() {
            job.report
                .review
                .push("VeeCut found no sentences in the narration, so it made no pictures.".into());
        }
    } else if find {
        // The person's own come first, one for each sentence.
        let own = visual_ids.len().min(shots.len());
        for (index, (id, shot)) in visual_ids.iter().zip(&shots).enumerate() {
            let id = std::slice::from_ref(id);
            let timed = Some((index, "broll"));
            let laid = lay_explainer_visuals(&mut p, id, &[*shot], job.req.motion, timed)?;
            past_openings(&mut p, &dir, &laid)?;
        }
        let share = Share {
            after: if own > 0 { shots[own - 1].1 } else { 0.0 },
            ..Share::WORDS
        };
        progress("Finding footage for the pictures");
        let motion = job.req.motion;
        let gate = || job.gate();
        let made = finding::illustrate(
            job.ws,
            &dir,
            &mut p,
            &said,
            share,
            &[],
            motion,
            progress,
            &gate,
        )?;
        finding::report(&mut job.report, &made.found, made.unanswered, made.warnings);
        if own == 0 && made.items.is_empty() {
            job.report.check(NO_PICTURES, Fix::Pictures);
        } else {
            below_pictures(&mut p.captions);
        }
    } else if visual_ids.is_empty() {
        // The words are the picture.
        job.report.check(NO_PICTURES, Fix::Pictures);
    } else if synced_picture {
        lay_explainer_synced_video(&mut p, &visual_ids[0], &plan.keep, job.req.motion)?;
        job.report
            .summary
            .push("Narration video's picture follows the same source cuts as its voice".into());
        check_visuals(job, explainer_visual_reviews(&p, &visual_ids, 1));
    } else {
        let laid = lay_explainer_visuals(&mut p, &visual_ids, &shots, job.req.motion, None)?;
        past_openings(&mut p, &dir, &laid)?;
        job.report.summary.push(format!(
            "{} for {}",
            super::count(visual_ids.len(), "picture"),
            super::count(shots.len(), "sentence")
        ));
        check_visuals(job, explainer_visual_reviews(&p, &visual_ids, shots.len()));
    }
    if let Some(copy) = &job.req.copy {
        // Heading cards sit at the top; captions move below them when they would collide.
        if p.captions.mode != CaptionMode::Off && p.captions.position < 0.4 {
            p.captions.position = 0.74;
            job.report
                .summary
                .push("Captions moved to the lower third, under the heading cards".into());
        }
        job.report
            .review
            .extend(add_explainer_headings(&mut p, &transcript, copy)?);
    }
    if job.req.script.is_none() {
        cut_summary(job, &plan.removed, transcript.duration, total);
    }
    add_captions(job, &mut p, std::slice::from_ref(&transcript))?;
    music_bed(job, &dir, &mut p, true)?;
    text_sfx(job, &dir, &mut p)?;
    job.finish(&dir, &mut p, progress)
}

const NO_PICTURES: &str =
    "There are no pictures yet, so the captions carry the video. Add some for more to look at.";

/// Makes room for pictures in a faceless video that had none: its large words go below the middle,
/// where the thing is, and are a little smaller.
pub(crate) fn below_pictures(captions: &mut CaptionStyle) {
    captions.position = 0.68;
    captions.size *= 0.75;
}

/// How the words look, and what is behind them, with a picture for all of it or not.
fn explainer_picture_style(
    p: &mut Project,
    said: &Transcript,
    total: f64,
    has_visuals: bool,
) -> Result<()> {
    if !has_visuals {
        let words: Vec<&str> = said.words.iter().map(|word| word.text.as_str()).collect();
        let starts: Vec<f64> = said.sentences().iter().map(|s| s.start).collect();
        scenery::lay(p, &words, &starts, total)?;
        // One to three big words. Narrow letters are the largest that fit; `captions::settle` finds
        // the size at which the longest words still do.
        let wide = p.canvas.width > p.canvas.height;
        let c = &mut p.captions;
        c.position = 0.5;
        c.size = c.size.max(if wide { 0.17 } else { 0.11 });
        c.max_words = 3;
        if c.font == CaptionStyle::default().font {
            c.font = "Anton".into();
        }
        if matches!(c.mode, CaptionMode::Off | CaptionMode::Subtitle) {
            c.mode = CaptionMode::Highlight;
        }
    } else if p.canvas.width > p.canvas.height && p.captions.position < 0.4 {
        p.captions.position = 0.8;
    }
    Ok(())
}

fn check_visuals(job: &mut Job, reviews: Vec<(String, Fix)>) {
    for (says, fix) in reviews {
        job.report.check(says, fix);
    }
}

fn explainer_visual_reviews(p: &Project, visuals: &[String], shots: usize) -> Vec<(String, Fix)> {
    let mut reviews = Vec::new();
    let reused = shots.saturating_sub(visuals.len());
    if reused > 0 {
        let shows = if reused == 1 {
            "sentence shows"
        } else {
            "sentences show"
        };
        reviews.push((
            format!("{reused} {shows} an earlier picture again, whatever is said there. Add {reused} more, in the order of the story."),
            Fix::Pictures,
        ));
    }
    // One line for all heavy crops: a vertical edit of landscape pictures crops every one of them.
    let canvas = p.canvas.width as f64 / p.canvas.height as f64;
    let cropped: Vec<String> = visuals
        .iter()
        .filter_map(|id| p.asset(id))
        .filter_map(|asset| {
            let source = asset.width.max(1) as f64 / asset.height.max(1) as f64;
            let kept = (source / canvas).min(canvas / source);
            (kept < 0.7).then(|| {
                let name = asset.path.file_name().unwrap_or(asset.path.as_os_str());
                format!("{} ({:.0}%)", name.to_string_lossy(), (1.0 - kept) * 100.0)
            })
        })
        .collect();
    if !cropped.is_empty() {
        let which = match cropped.len() {
            ..=3 => cropped.join(", "),
            many => format!("{many} of {} pictures", visuals.len()),
        };
        reviews.push((
            format!("A lot is cut off {which}. Check that nothing important is missing."),
            Fix::ShowWhole,
        ));
    }
    reviews
}

fn add_explainer_headings(
    p: &mut Project,
    transcript: &Transcript,
    copy: &str,
) -> Result<Vec<String>> {
    let mut headings = Vec::new();
    let mut reviews = Vec::new();
    let placed = transcript.placed_words(p);
    let mut after = -1.0;
    for line in copy.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let exact = transcript
            .find_phrase(p, line)
            .ok()
            .and_then(|matches| matches.into_iter().find(|m| m.timeline_start > after))
            .map(|m| m.timeline_start);
        // ponytail: literal topic words only; unmatched paraphrases need a manual heading op.
        let words: Vec<_> = line
            .split_whitespace()
            .filter_map(explainer_topic_word)
            .collect();
        let matched = exact.or_else(|| {
            if words.is_empty() {
                return None;
            }
            transcript.sentences().iter().find_map(|sentence| {
                let spoken: Vec<_> = placed
                    .iter()
                    .filter(|word| {
                        word.source_start >= sentence.start
                            && word.source_start <= sentence.end
                            && word.timeline_start > after
                    })
                    .filter_map(|word| {
                        Some((explainer_topic_word(&word.text)?, word.timeline_start))
                    })
                    .collect();
                if words
                    .iter()
                    .all(|word| spoken.iter().any(|(text, _)| text == word))
                {
                    spoken
                        .iter()
                        .find(|(word, _)| words.contains(word))
                        .map(|(_, at)| *at)
                } else {
                    None
                }
            })
        });
        if let Some(start) = matched {
            headings.push((line, start));
            after = start;
        } else {
            reviews.push(format!(
                "The heading \"{line}\" was left out: nothing said matches it. Add it as text where it belongs."
            ));
        }
    }
    for (index, &(line, start)) in headings.iter().enumerate() {
        let end = headings.get(index + 1).map_or(p.duration(), |(_, at)| *at);
        ops::apply(
            p,
            &Op::AddText {
                text: line.into(),
                start,
                duration: (end - start).min(4.0),
                preset: TextPreset::Card,
                position: Some(Point::new(0.5, 0.18)),
                style: Some(TextStyle::unboxed()),
                anim_in: Some(Anim::SlideUp),
                anim_out: Some(Anim::Fade),
                track: None,
            },
        )?;
    }
    Ok(reviews)
}

fn explainer_topic_word(text: &str) -> Option<String> {
    let word = text
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    (!word.is_empty()
        && !matches!(
            word.as_str(),
            "a" | "an"
                | "the"
                | "our"
                | "of"
                | "in"
                | "on"
                | "to"
                | "is"
                | "are"
                | "and"
                | "or"
                | "like"
        ))
    .then_some(word)
}

fn lay_explainer_synced_video(
    p: &mut Project,
    visual: &str,
    keep: &[(f64, f64)],
    motion: Option<super::ExplainerMotion>,
) -> Result<()> {
    let mut cursor = 0.0;
    let shots: Vec<_> = keep
        .iter()
        .filter(|(start, end)| end - start > 0.1)
        .map(|(start, end)| {
            let at = cursor;
            cursor += end - start;
            (at, cursor)
        })
        .collect();
    lay_explainer_visuals(p, &[visual.into()], &shots, motion, None)?;
    let ids: Vec<_> = p.main().items.iter().map(|item| item.id.clone()).collect();
    for (id, &(source_start, _)) in ids
        .into_iter()
        .zip(keep.iter().filter(|(start, end)| end - start > 0.1))
    {
        ops::apply(
            p,
            &Op::Patch {
                item: id,
                patch: serde_json::json!({ "src_in": source_start }),
            },
        )?;
    }
    Ok(())
}

/// Gives the videos among the clips `laid` their own footage: past the slate or title card they open
/// with, one stretch after the other, and without black. One without the room for that stays as it is.
fn past_openings(p: &mut Project, dir: &Path, laid: &[String]) -> Result<()> {
    let mut next: HashMap<String, f64> = HashMap::new();
    for id in laid {
        let item = p.item(id).context("clip vanished")?;
        let clip = item.clip().context("a picture is a clip")?;
        let asset = p.asset(&clip.asset).context("visual vanished")?;
        let (long, len) = (asset.duration, item.duration);
        if asset.kind != AssetKind::Video || long < len + 1.0 {
            continue;
        }
        let goes_on = next.get(&asset.id).filter(|&&from| from + len <= long);
        let from = goes_on.map_or_else(|| super::documentary::past_opening(long), |&from| from);
        let start = super::shows_from(&p.asset_path(dir, asset), long, from, len);
        next.insert(asset.id.clone(), start + len);
        let (item, patch) = (id.clone(), serde_json::json!({ "src_in": start }));
        ops::apply(p, &Op::Patch { item, patch })?;
    }
    Ok(())
}

/// Fill main-track sentences, or lay timed pictures on an overlay track, starting with the
/// supplied shot index. Returns the new items.
pub(super) fn lay_explainer_visuals(
    p: &mut Project,
    visuals: &[String],
    shots: &[(f64, f64)],
    motion: Option<super::ExplainerMotion>,
    timed_shot: Option<(usize, &str)>,
) -> Result<Vec<String>> {
    use super::ExplainerMotion;

    if visuals.is_empty() {
        bail!("explainer visuals cannot be empty");
    }
    let mut cursor = vec![0.0; visuals.len()];
    let mut edits = Vec::new();
    let mut motions = Vec::new();
    for (n, &(start, end)) in shots.iter().enumerate() {
        let k = n % visuals.len();
        let asset = p.asset(&visuals[k]).context("visual vanished")?;
        let video = asset.kind == AssetKind::Video;
        if video && (!asset.duration.is_finite() || asset.duration <= 1e-6) {
            bail!(
                "visual {} has no usable video duration",
                asset.path.display()
            );
        }
        let duration = end - start;
        if !duration.is_finite() || duration <= 1e-6 {
            bail!("explainer shot must have a positive finite duration");
        }
        let camera = match motion {
            Some(ExplainerMotion::Hold) => None,
            None if video => None,
            mode => {
                // At 1x the decoded frame has no pan room, even when cover crops the source.
                // Reserve room first, then express its focus offsets in source coordinates.
                let push = mode == Some(ExplainerMotion::Push);
                let from_scale = if push { 1.0 } else { 1.06 };
                let room = (1.0 - 1.0 / from_scale) * 0.4;
                let source = asset.width.max(1) as f32 / asset.height.max(1) as f32;
                let canvas = p.canvas.width as f32 / p.canvas.height as f32;
                let dx = room * (canvas / source).min(1.0);
                let dy = room * (source / canvas).min(1.0);
                let direction = if (n + timed_shot.map_or(0, |(shot, _)| shot)).is_multiple_of(2) {
                    1.0
                } else {
                    -1.0
                };
                let from = Point::new(0.5 - direction * dx, 0.5 - direction * dy);
                let to = Point::new(0.5 + direction * dx, 0.5 + direction * dy);
                Some(KenBurns {
                    from_scale,
                    to_scale: 1.12,
                    from_focus: Some(from),
                    to_focus: Some(to),
                    smooth: mode.is_some(),
                    phase: [0.0, 1.0],
                })
            }
        };
        if video && cursor[k] + duration > asset.duration {
            cursor[k] = 0.0;
        }
        // Bound allocation even for corrupt metadata claiming microsecond-long footage.
        let segments = if video {
            (duration / asset.duration).ceil()
        } else {
            1.0
        };
        if segments > 10_000.0 {
            bail!(
                "visual {} is too short for this shot; use a longer video or a still",
                asset.path.display()
            );
        }
        let mut elapsed = 0.0;
        for segment in 0..segments as usize {
            // Equal segments avoid an unusably tiny final clip near a whole-loop boundary.
            let len = if segment + 1 == segments as usize {
                duration - elapsed
            } else {
                duration / segments
            };
            if segments > 1.0 {
                cursor[k] = 0.0;
            }
            edits.push(Op::AddClip {
                asset: asset.id.clone(),
                track: Some(timed_shot.map_or("main", |(_, track)| track).into()),
                start: timed_shot.map(|_| start + elapsed),
                index: None,
                src_in: cursor[k],
                duration: Some(len),
                frame: None,
                volume: Some(0.0),
                duck: None,
            });
            let mut segment_camera = camera.clone();
            if let Some(camera) = segment_camera.as_mut() {
                camera.phase = [
                    (elapsed / duration).clamp(0.0, 1.0) as f32,
                    ((elapsed + len) / duration).clamp(0.0, 1.0) as f32,
                ];
            }
            motions.push(segment_camera);
            elapsed += len;
            if video {
                cursor[k] += len;
                if cursor[k] >= asset.duration - 1e-6 {
                    cursor[k] = 0.0;
                }
            }
        }
    }
    let added = ops::apply_all(p, &edits)?;
    let items: Vec<String> = added.into_iter().flat_map(|op| op.items).collect();
    for (id, camera) in items.iter().zip(motions) {
        ops::apply(
            p,
            &Op::Patch {
                item: id.clone(),
                patch: serde_json::json!({ "muted": true, "ken_burns": camera }),
            },
        )?;
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::apply;
    use crate::project::{Asset, Canvas, ItemBody, SCENERY};
    use crate::transcript::TranscriptWord;

    #[test]
    fn missing_picture_keeps_caption_fallback_and_later_visual_times() {
        let mut p = explainer_project(1.0);
        lay_voice(&mut p, "voice", &[(0.0, 10.0)]).unwrap();
        let slots = [Some("still".to_string()), None, Some("short".to_string())];
        let shots = [(0.0, 2.0), (2.0, 6.0), (6.0, 10.0)];
        let all = slots.iter().all(Option::is_some);
        explainer_picture_style(&mut p, &spoken(), 10.0, all).unwrap();
        for (index, (slot, &shot)) in slots.iter().zip(&shots).enumerate() {
            if let Some(id) = slot {
                let timed = Some((index, "broll"));
                lay_explainer_visuals(&mut p, std::slice::from_ref(id), &[shot], None, timed)
                    .unwrap();
            }
        }
        p.validate().unwrap();
        let pictures = &p.tracks.iter().find(|t| t.id == "broll").unwrap().items;
        assert_eq!(pictures[0].start, 0.0);
        assert_eq!(pictures[0].end(), 2.0);
        assert_eq!(
            pictures[1].start, 6.0,
            "failed middle line must not ripple later pictures"
        );
        assert_eq!(pictures.last().unwrap().end(), 10.0);
        assert!(p.main().items.is_empty());
        assert_eq!(p.captions.position, 0.5);
        assert_eq!(p.captions.max_words, 3);
        assert!(p.captions.size >= 0.08);
    }

    #[test]
    fn footage_begins_past_its_title_card_and_goes_on_from_there() {
        let Ok(ffmpeg) = crate::media::ffmpeg() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let film = tmp.path().join("film.mp4");
        let filter = "color=blue:s=160x90:r=10:d=3[a];testsrc2=s=160x90:r=10:d=17[b];[a][b]concat";
        let mut make = std::process::Command::new(ffmpeg);
        make.args([
            "-v",
            "error",
            "-filter_complex",
            filter,
            "-pix_fmt",
            "yuv420p",
        ]);
        crate::media::run(make.arg(&film)).unwrap();
        let mut p = explainer_project(20.0);
        let short = p
            .assets
            .iter_mut()
            .find(|asset| asset.id == "short")
            .unwrap();
        short.path = film;
        let shots = [(0.0, 3.0), (3.0, 6.0)];
        let laid = lay_explainer_visuals(&mut p, &["short".into()], &shots, None, None).unwrap();
        past_openings(&mut p, tmp.path(), &laid).unwrap();
        let starts = laid
            .iter()
            .map(|id| p.item(id).unwrap().clip().unwrap().src_in);
        let starts: Vec<f64> = starts.collect();
        assert!(
            starts[0] >= 3.0 && starts[1] >= starts[0] + 3.0,
            "{starts:?}"
        );
    }

    #[test]
    fn separately_generated_stills_keep_alternating_glide_direction() {
        let mut p = explainer_project(1.0);
        for index in 0..2 {
            let start = index as f64 * 3.0;
            lay_explainer_visuals(
                &mut p,
                &["still".into()],
                &[(start, start + 3.0)],
                Some(super::super::ExplainerMotion::Glide),
                Some((index, "broll")),
            )
            .unwrap();
        }
        let pictures = &p.tracks.iter().find(|t| t.id == "broll").unwrap().items;
        let first = pictures[0].clip().unwrap().ken_burns.as_ref().unwrap();
        let second = pictures[1].clip().unwrap().ken_burns.as_ref().unwrap();
        assert_ne!(first.from_focus, first.to_focus);
        assert_eq!(first.from_focus, second.to_focus);
        assert_eq!(first.to_focus, second.from_focus);
        assert!(first.smooth && second.smooth);
    }

    fn spoken() -> Transcript {
        let words = ["Keys", "stay", "here.", "Phones", "too."];
        Transcript {
            asset: "voice".into(),
            provider: "test".into(),
            language: None,
            duration: 10.0,
            words: (words.iter().enumerate())
                .map(|(i, text)| TranscriptWord {
                    text: (*text).into(),
                    start: i as f64 * 2.0,
                    end: i as f64 * 2.0 + 1.9,
                    confidence: None,
                })
                .collect(),
        }
    }

    fn explainer_project(video_duration: f64) -> Project {
        let mut p = Project::new("explainer", VideoKind::Explainer, Canvas::vertical());
        for (id, kind, duration) in [
            ("short", AssetKind::Video, video_duration),
            ("still", AssetKind::Image, 0.0),
            ("voice", AssetKind::Audio, 10.0),
        ] {
            p.assets.push(Asset {
                id: id.into(),
                path: format!("{id}.test").into(),
                kind,
                role: if id == "voice" {
                    AssetRole::Voice
                } else {
                    AssetRole::Source
                },
                duration,
                width: if kind == AssetKind::Audio { 0 } else { 640 },
                height: if kind == AssetKind::Audio { 0 } else { 360 },
                fps: 30.0,
                has_audio: kind != AssetKind::Image,
            });
        }
        p
    }

    #[test]
    fn short_explainer_video_keeps_sentence_boundaries_and_full_voice() {
        use super::super::ExplainerMotion;
        for motion in [
            None,
            Some(ExplainerMotion::Hold),
            Some(ExplainerMotion::Push),
            Some(ExplainerMotion::Glide),
        ] {
            let mut p = explainer_project(1.0);
            lay_voice(&mut p, "voice", &[(0.0, 10.0)]).unwrap();
            lay_explainer_visuals(
                &mut p,
                &["short".into(), "still".into()],
                &[(0.0, 2.9), (2.9, 6.12), (6.12, 10.0)],
                motion,
                None,
            )
            .unwrap();
            p.validate().unwrap();
            let main = &p.main().items;
            let still = main
                .iter()
                .find(|i| i.clip().unwrap().asset == "still")
                .unwrap();
            assert!((still.start - 2.9).abs() < 1e-9);
            assert!((still.end() - 6.12).abs() < 1e-9);
            assert!((main.last().unwrap().end() - 10.0).abs() < 1e-9);
            let voice = p
                .tracks
                .iter()
                .flat_map(|t| &t.items)
                .find(|i| i.clip().is_some_and(|c| c.asset == "voice"))
                .unwrap();
            assert_eq!(voice.end(), 10.0);
            for pair in main.windows(2) {
                assert!((pair[0].end() - pair[1].start).abs() < 1e-9);
                let (a, b) = (pair[0].clip().unwrap(), pair[1].clip().unwrap());
                if a.asset == b.asset {
                    if let (Some(a), Some(b)) = (&a.ken_burns, &b.ken_burns) {
                        assert_eq!(a.phase[1], b.phase[0], "camera must not reset on repeat");
                    }
                }
            }
            for item in main {
                let clip = item.clip().unwrap();
                assert!(clip.muted);
                assert_eq!(clip.volume, 0.0);
                assert_eq!(
                    clip.ken_burns.is_some(),
                    match motion {
                        Some(ExplainerMotion::Hold) => false,
                        None => clip.asset == "still",
                        _ => true,
                    }
                );
                if let Some(camera) = &clip.ken_burns {
                    assert_eq!(camera.smooth, motion.is_some());
                    if motion == Some(ExplainerMotion::Push) {
                        assert_eq!(camera.from_focus, Some(Point::new(0.5, 0.5)));
                        assert_eq!(camera.to_focus, camera.from_focus);
                    }
                }
            }
        }
    }

    #[test]
    fn explainer_rejects_unusable_visuals_and_handles_near_whole_repeats() {
        for duration in [0.0, 1e-7] {
            let mut p = explainer_project(duration);
            let error = lay_explainer_visuals(&mut p, &["short".into()], &[(0.0, 3.0)], None, None)
                .unwrap_err()
                .to_string();
            assert!(error.contains("no usable video duration"), "{error}");
            assert!(p.main().items.is_empty());
        }
        let mut p = explainer_project(1.0);
        lay_explainer_visuals(&mut p, &["short".into()], &[(0.0, 2.0000001)], None, None).unwrap();
        assert!((p.main().items.last().unwrap().end() - 2.0000001).abs() < 1e-9);
    }

    #[test]
    fn explainer_glide_never_clamps_or_lurches_on_vertical_canvas() {
        use super::super::ExplainerMotion;
        use crate::project::Rect;

        for (width, height) in [(1920, 1080), (1080, 1920), (900, 1800)] {
            for shot in 0..2 {
                let mut p = explainer_project(1.0);
                p.assets[1].width = width;
                p.assets[1].height = height;
                let shots = vec![(0.0, 10.0); shot + 1];
                lay_explainer_visuals(
                    &mut p,
                    &["still".into()],
                    &shots,
                    Some(ExplainerMotion::Glide),
                    None,
                )
                .unwrap();
                let clip = p.main().items[shot].clip().unwrap();
                let camera = clip.ken_burns.as_ref().unwrap();
                let mut previous: Option<(f32, f32)> = None;
                let mut previous_step: Option<(f32, f32)> = None;
                for frame in 0..=300 {
                    let t = frame as f64 / 30.0;
                    let transform = crate::render::canvas_rect(
                        clip,
                        (width, height),
                        (1080, 1920),
                        t,
                        10.0,
                        Rect::FULL,
                    );
                    let phase = camera.progress(t / 10.0);
                    let from = camera.from_focus.unwrap();
                    let to = camera.to_focus.unwrap();
                    let focus = Point::new(
                        from.x + (to.x - from.x) * phase,
                        from.y + (to.y - from.y) * phase,
                    );
                    // A free (unclamped) zoom window puts its requested focus at canvas center.
                    assert!((transform.x + focus.x * transform.w - 0.5).abs() < 1e-5);
                    assert!((transform.y + focus.y * transform.h - 0.5).abs() < 1e-5);
                    let center = (
                        (transform.x + 0.5 * transform.w) * 1080.0,
                        (transform.y + 0.5 * transform.h) * 1920.0,
                    );
                    if let Some((x, y)) = previous {
                        let step = (center.0 - x, center.1 - y);
                        if let Some((dx, dy)) = previous_step {
                            assert!((step.0 - dx).abs() < 0.1, "horizontal lurch at {frame}");
                            assert!((step.1 - dy).abs() < 0.1, "vertical lurch at {frame}");
                        }
                        previous_step = Some(step);
                    }
                    previous = Some(center);
                }
                assert_ne!(camera.from_focus, camera.to_focus);
            }
        }
    }

    #[test]
    fn explainer_headings_follow_spoken_topics_and_report_unmatched_lines() {
        let mut p = explainer_project(1.0);
        let mut t = transcript(
            "Our solar system has many rocks. Another sentence comes first. \
             This force is called the Yarkovsky effect. More follows.",
        );
        t.asset = "voice".into();
        lay_voice(&mut p, "voice", &[(0.0, 10.0)]).unwrap();
        let reviews = add_explainer_headings(
            &mut p,
            &t,
            "Our solar system\nThe Yarkovsky effect\nUnspoken topic",
        )
        .unwrap();
        let headings: Vec<_> = p
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter(|item| matches!(&item.body, ItemBody::Text(_)))
            .collect();
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].start, 0.0);
        let spoken = t
            .words
            .iter()
            .find(|word| word.text == "the")
            .unwrap()
            .start;
        assert!((headings[1].start - spoken).abs() < 1e-9);
        assert!(headings[0].end() <= headings[1].start);
        assert_eq!(reviews.len(), 1);
        assert!(reviews[0].contains("Unspoken topic"));
    }

    #[test]
    fn explainer_topic_heading_matches_kept_voice_after_source_cuts() {
        let mut p = explainer_project(1.0);
        let mut t = transcript("Discard this. Asteroids such as Bennu are rocky.");
        t.asset = "voice".into();
        lay_voice(&mut p, "voice", &[(0.8, 8.0)]).unwrap();
        let reviews = add_explainer_headings(&mut p, &t, "Asteroids and Bennu").unwrap();
        assert!(reviews.is_empty());
        let heading = p
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .find(|item| matches!(&item.body, ItemBody::Text(_)))
            .unwrap();
        assert_eq!(heading.start, 0.0);
    }

    #[test]
    fn explainer_narration_video_picture_follows_every_voice_cut() {
        let mut p = explainer_project(30.0);
        let keep = [(5.4, 8.4), (15.0, 19.0), (22.0, 26.0)];
        lay_voice(&mut p, "short", &keep).unwrap();
        lay_explainer_synced_video(&mut p, "short", &keep, None).unwrap();
        let voice = p.tracks.iter().find(|track| track.name == "Voice").unwrap();
        assert_eq!(p.main().items.len(), voice.items.len());
        for (picture, voice) in p.main().items.iter().zip(&voice.items) {
            assert_eq!(picture.start, voice.start);
            assert_eq!(picture.duration, voice.duration);
            assert_eq!(picture.clip().unwrap().src_in, voice.clip().unwrap().src_in);
            assert!(picture.clip().unwrap().muted);
        }
        p.validate().unwrap();
    }

    #[test]
    fn words_without_pictures_are_large_in_the_middle_of_a_moving_background() {
        let mut p = explainer_project(1.0);
        p.captions.mode = CaptionMode::Off;
        explainer_picture_style(&mut p, &spoken(), 10.0, false).unwrap();
        assert!(p.track(SCENERY).unwrap().locked);
        assert_eq!(p.captions.position, 0.5);
        assert!(p.captions.size >= 0.08);
        assert_eq!(p.captions.max_words, 3);
        assert_eq!(p.captions.mode, CaptionMode::Highlight);
    }

    #[test]
    fn explainer_landscape_captions_default_below_picture_subject() {
        let mut p = explainer_project(1.0);
        p.canvas = Canvas::landscape();
        p.captions.position = 0.25;
        explainer_picture_style(&mut p, &spoken(), 10.0, true).unwrap();
        assert_eq!(p.captions.position, 0.8);
        p.captions.position = 0.65;
        explainer_picture_style(&mut p, &spoken(), 10.0, true).unwrap();
        assert_eq!(
            p.captions.position, 0.65,
            "keep already safe style position"
        );
    }

    #[test]
    fn explainer_reviews_count_reused_shots() {
        let p = explainer_project(1.0);
        let reviews = explainer_visual_reviews(&p, &["still".into()], 4);
        assert!(reviews.iter().any(|(_, fix)| *fix == Fix::Pictures));
        let reviews = explainer_visual_reviews(&p, &["still".into()], 1);
        assert!(reviews.iter().all(|(_, fix)| *fix != Fix::Pictures));
    }

    #[test]
    fn explainer_reviews_warn_about_heavy_crop_and_offer_native_contain() {
        let mut p = explainer_project(1.0);
        let reviews = explainer_visual_reviews(&p, &["still".into()], 1);
        assert!(reviews.iter().any(|(_, fix)| *fix == Fix::ShowWhole));
        p.assets[1].width = p.canvas.width;
        p.assets[1].height = p.canvas.height;
        assert!(explainer_visual_reviews(&p, &["still".into()], 1).is_empty());
    }

    #[test]
    fn explainer_invalid_broll_does_not_create_project() {
        let dir = tempfile::tempdir().unwrap();
        let ws = crate::workspace::Workspace {
            root: dir.path().into(),
        };
        let voice = dir.path().join("voice.wav");
        // A one-second silent PCM WAV: no render, model, network or fixture media.
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&32036u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&32000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&32000u32.to_le_bytes());
        wav.resize(32044, 0);
        std::fs::write(&voice, wav).unwrap();
        let bad = dir.path().join("headings.txt");
        std::fs::write(&bad, "Not media").unwrap();
        let mut req = super::super::EditRequest::new(VideoKind::Explainer);
        req.voice = Some(voice);
        req.broll.push(bad);
        let mut job = Job {
            ws: &ws,
            req: &req,
            style: crate::style::Style::default(),
            report: super::super::EditReport::default(),
            approve_pictures: &mut |q| Ok(q.credits),
            cancel: Default::default(),
        };
        assert!(explainer(&mut job, &mut |_| {}).is_err());
        assert!(!dir.path().join("projects").exists());
    }

    fn transcript(text: &str) -> Transcript {
        let words: Vec<_> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, text)| TranscriptWord {
                text: text.into(),
                start: i as f64 * 0.4,
                end: i as f64 * 0.4 + 0.3,
                confidence: None,
            })
            .collect();
        Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: words.last().map_or(0.0, |w| w.end),
            words,
        }
    }

    #[test]
    fn automatic_hook_keeps_complete_sentences_and_scores_later_candidates() {
        let t = transcript(
            "You know I got the opportunity to visit a place far away yesterday. \
             We walked home. Why do you always quit?",
        );
        let (text, end) = hook_from(&t).unwrap();
        assert_eq!(text.replace('*', ""), "Why do you always quit?");
        assert_eq!(end, t.words.last().unwrap().end);

        let first = transcript("We walked home. Why do you always quit?");
        let (text, end) = hook_from(&first).unwrap();
        assert_eq!(text.replace('*', ""), "We walked home");
        assert_eq!(end, first.sentences()[0].end);

        let long_title = transcript(
            "You know I got the opportunity to visit a place far away yesterday. \
             Extraordinary discoveries change everything about interplanetary exploration.",
        );
        let (text, end) = hook_from(&long_title).unwrap();
        assert_eq!(
            text.replace('*', ""),
            "Extraordinary discoveries change everything about interplanetary exploration"
        );
        assert_eq!(end, long_title.words.last().unwrap().end);
    }

    #[test]
    fn automatic_hook_omits_long_or_unfinished_sentences_and_nothing_is_wrong_then() {
        let ws = crate::workspace::Workspace { root: ".".into() };
        let req = super::super::EditRequest::new(VideoKind::TalkingHeadShort);
        for text in [
            "You know I got the opportunity to visit a place far away yesterday.",
            "You know I got the opportunity to",
        ] {
            let t = transcript(text);
            assert!(hook_from(&t).is_none());
            let mut job = Job {
                ws: &ws,
                req: &req,
                style: crate::style::Style::default(),
                report: super::super::EditReport::default(),
                approve_pictures: &mut |q| Ok(q.credits),
                cancel: Default::default(),
            };
            let mut p = Project::new("t", req.kind, Canvas::vertical());
            add_hook(&mut job, &mut p, &t, None).unwrap();
            assert!(p.tracks.iter().all(|track| track.items.is_empty()));
            assert!(job.report.review.is_empty(), "a title is a choice");
        }
    }

    #[test]
    fn explicit_hook_is_preserved_without_automatic_review() {
        let ws = crate::workspace::Workspace { root: ".".into() };
        let mut req = super::super::EditRequest::new(VideoKind::TalkingHeadShort);
        let text = "You know I got the opportunity to choose my own *hook* unchanged";
        req.hook = Some(text.into());
        let mut job = Job {
            ws: &ws,
            req: &req,
            style: crate::style::Style::default(),
            report: super::super::EditReport::default(),
            approve_pictures: &mut |q| Ok(q.credits),
            cancel: Default::default(),
        };
        let mut p = Project::new("t", req.kind, Canvas::vertical());
        add_hook(&mut job, &mut p, &transcript("Nothing fits"), None).unwrap();
        let hooks: Vec<_> = p.tracks.iter().flat_map(|track| &track.items).collect();
        assert_eq!(hooks.len(), 1);
        let ItemBody::Text(hook) = &hooks[0].body else {
            panic!("hook must be text");
        };
        assert_eq!(hook.text, text);
        assert!(job.report.review.is_empty());
    }

    fn speech_project() -> Project {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(Asset {
            id: "a".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 30.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        });
        apply(
            &mut p,
            &Op::AddClip {
                asset: "a".into(),
                track: None,
                start: None,
                index: None,
                src_in: 0.0,
                duration: Some(12.0),
                frame: None,
                volume: None,
                duck: None,
            },
        )
        .unwrap();
        p
    }

    #[test]
    fn clips_keep_twenty_seconds_after_pause_cuts_and_short_keeps() {
        let mut t = transcript(&"Creators can learn. ".repeat(67));
        for word in &mut t.words {
            word.end = word.start + 0.15;
        }
        t.duration = t.words.last().unwrap().end;
        let keep: Vec<_> = t.words.iter().map(|w| (w.start, w.end)).collect();
        let moments = analyze::highlights(&t, &keep, 20.0, 60.0, 1, &[]);
        assert_eq!(moments.len(), 1);
        let m = &moments[0];
        let ranges: Vec<_> = keep
            .iter()
            .map(|&(a, b)| (a.max(m.start), b.min(m.end)))
            .filter(|(a, b)| b > a)
            .collect();
        let mut p = speech_project();
        p.main_mut().items.clear();
        p.assets[0].duration = t.duration;
        lay_main(&mut p, "a", &ranges).unwrap();
        assert!((20.0..=60.0).contains(&p.duration()), "{}", p.duration());
        assert!(p.main().items.iter().all(|i| i.duration < 0.2));
    }

    #[test]
    fn tutorial_restores_mislabeled_speech_and_speeds_only_silence() {
        let mut p = speech_project();
        p.main_mut().items.clear();
        let mut t = transcript("Quiet narration.");
        for (i, word) in t.words.iter_mut().enumerate() {
            word.start = 2.0 + i as f64;
            word.end = word.start + 0.4;
        }
        let plan = analyze::CutPlan {
            keep: vec![(0.0, 1.0), (5.0, 6.0), (10.0, 12.0)],
            removed: [(1.0, 5.0), (6.0, 10.0)]
                .into_iter()
                .map(|(start, end)| analyze::Removal {
                    start,
                    end,
                    reason: CutReason::Silence,
                    text: String::new(),
                    review: false,
                    note: String::new(),
                    again: None,
                })
                .collect(),
        };
        lay_tutorial(&mut p, "a", &plan, &t).unwrap();
        for word in &t.words {
            assert!(
                p.main().items.iter().any(|item| {
                    let c = item.clip().unwrap();
                    c.src_in <= word.start
                        && c.src_out(item.duration) >= word.end
                        && c.speed == 1.0
                        && !c.muted
                }),
                "{word:?}"
            );
        }
        let fast: Vec<_> = p
            .main()
            .items
            .iter()
            .filter(|i| i.clip().unwrap().speed > 1.0)
            .collect();
        assert_eq!(fast.len(), 1);
        assert_eq!(
            p.main().items.len(),
            3,
            "the speech joins the clips around it"
        );
        let c = fast[0].clip().unwrap();
        assert!(c.src_in >= 6.0 && c.src_out(fast[0].duration) <= 10.0 && c.muted);
        let label = p
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .find_map(|i| {
                if let ItemBody::Text(text) = &i.body {
                    Some(text)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(label.position, Some(speed_place(&p.canvas)));
    }

    #[test]
    fn cameras_change_with_the_cut_when_a_speaker_starts_next_to_it() {
        let turns = [(0.0, 0), (5.1, 1), (9.0, 0), (13.8, 1)];
        // The second speaker starts 0.1 s after a cut, and once more 0.2 s before the last one.
        let shots = camera_shots(&[(0.0, 4.0), (5.0, 14.0), (20.0, 20.5)], &turns, 2);
        assert_eq!(
            shots,
            [
                (0.0, 4.0, 0),
                (5.0, 9.0, 1),
                (9.0, 14.0, 0),
                (20.0, 20.5, 1)
            ]
        );
        let played: f64 = shots.iter().map(|(a, b, _)| b - a).sum();
        assert_eq!(played, 13.5, "the picture is as long as the voice");
    }

    #[test]
    fn short_automatic_hook_holds_for_three_seconds() {
        let ws = crate::workspace::Workspace { root: ".".into() };
        let req = super::super::EditRequest::new(VideoKind::TalkingHeadShort);
        let mut job = Job {
            ws: &ws,
            req: &req,
            style: crate::style::Style::default(),
            report: super::super::EditReport::default(),
            approve_pictures: &mut |q| Ok(q.credits),
            cancel: Default::default(),
        };
        let mut p = speech_project();
        add_hook(&mut job, &mut p, &transcript("Umalis na ako."), None).unwrap();
        let hook = p
            .tracks
            .iter()
            .flat_map(|t| &t.items)
            .find(|i| matches!(i.body, ItemBody::Text(_)))
            .unwrap();
        assert_eq!(hook.start, 0.0);
        assert_eq!(hook.duration, 3.0);
    }

    #[test]
    fn a_second_sound_track_is_pointed_out() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = crate::workspace::Workspace { root: ".".into() };
        let req = super::super::EditRequest::new(VideoKind::Tutorial);
        for (maps, tracks) in [
            (&["-map", "0", "-map", "1"][..], 1),
            (&["-map", "0", "-map", "1", "-map", "2"], 2),
        ] {
            let file = dir.path().join(format!("screen-{tracks}.mkv"));
            let mut cmd = media::ffmpeg_command().unwrap();
            for input in ["color=s=64x36:r=10:d=1", "sine=d=1", "anullsrc=d=1"] {
                cmd.args(["-f", "lavfi", "-t", "1", "-i", input]);
            }
            cmd.args(maps).arg(&file);
            media::run(&mut cmd).unwrap();
            let mut job = Job {
                ws: &ws,
                req: &req,
                style: crate::style::Style::default(),
                report: super::super::EditReport::default(),
                approve_pictures: &mut |q| Ok(q.credits),
                cancel: Default::default(),
            };
            let info = recording(&file, true).unwrap();
            assert_eq!(info.audio_tracks, tracks);
            note_tracks(&mut job, &file, &info);
            assert_eq!(job.report.review.len(), (tracks - 1) as usize);
        }
    }

    #[test]
    fn a_clip_has_room_for_its_last_word_and_nothing_of_the_next_one() {
        let word = |text: &str, start: f64, end: f64| crate::transcript::TranscriptWord {
            text: text.into(),
            start,
            end,
            confidence: None,
        };
        let mut t = Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 12.0,
            words: vec![
                word("Before.", 0.2, 1.0),
                word("We", 1.1, 1.4),
                word("land.", 1.4, 5.0),
                word("After", 8.0, 8.5),
                word("that.", 8.5, 9.0),
            ],
        };
        let clip = |t: &Transcript| {
            let plan = analyze::plan_cuts(t, &[], 0, &analyze::CutSettings::natural());
            let m = analyze::Highlight {
                start: 1.1,
                end: 5.0,
                score: 1.0,
                title: String::new(),
                reason: String::new(),
            };
            moment(&plan, t, &m)
        };
        assert_eq!(clip(&t), [(1.05, 5.35)]);
        t.words[3].start = 5.1;
        assert_eq!(clip(&t), [(1.05, 5.05)]);
    }

    #[test]
    fn mistake_reviews_require_listening_and_protect_unique_speech() {
        let ws = crate::workspace::Workspace { root: ".".into() };
        let req = super::super::EditRequest::new(VideoKind::TalkingHeadLong);
        let mut job = Job {
            ws: &ws,
            req: &req,
            style: crate::style::Style::default(),
            report: super::super::EditReport::default(),
            approve_pictures: &mut |q| Ok(q.credits),
            cancel: Default::default(),
        };
        let maybe = |start: f64, text: &str, again: Option<f64>| analyze::Removal {
            start,
            end: start + 3.0,
            reason: CutReason::Retake,
            text: text.into(),
            review: true,
            note: "Opening repeats later with a different continuation".into(),
            again,
        };
        note_reviews(
            &mut job,
            &[
                maybe(75.0, "So the surface was unexpected.", None),
                maybe(142.1, "so,", None),
                maybe(142.4, "so,", None),
                maybe(150.0, "We had expected sand.", Some(212.0)),
            ],
        );
        let review = &job.report.review;
        assert!(review[0].contains("Listen"));
        assert!(review[0].contains("at 1:15 of the recording"));
        assert!(review[0].contains("So the surface was unexpected."));
        // One thing to look at is one line, and both times are there to listen to.
        assert_eq!(review.len(), 3, "{review:?}");
        assert!(review[2].contains("at 2:30 of the recording") && review[2].contains("3:32"));
    }

    #[test]
    fn punch_ins_use_word_gaps_and_bound_wide_and_punched_shots() {
        let p = speech_project();
        // Dense narration without punctuation or a 0.12 s phrase gap.
        let words = (0..30)
            .map(|i| {
                let start = i as f64 * 0.4;
                TranscriptWord {
                    text: "word".into(),
                    start,
                    end: start + 0.3,
                    confidence: None,
                }
            })
            .collect();
        let t = Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 12.0,
            words,
        };
        for punctuated in [false, true] {
            let mut p = p.clone();
            let mut t = t.clone();
            if punctuated {
                for word in t.words.iter_mut().skip(4).step_by(5) {
                    word.text.push(',');
                }
            }
            punch_ins(&mut p, &t, Camera::for_kind(VideoKind::Clips));
            let zooms = &p.main().items[0].clip().unwrap().zooms;
            assert!(zooms.len() >= 2, "{zooms:?}");
            // Wide and punched shots alternate, so punched intervals never touch.
            for pair in zooms.windows(2) {
                assert!(
                    pair[1].at > pair[0].at + pair[0].duration + 1.0,
                    "{zooms:?}"
                );
            }
            assert!(
                zooms
                    .iter()
                    .all(|z| z.duration <= 2.8 + 1e-6 && z.scale == 1.15)
            );
            let mut cursor = 0.0;
            for zoom in zooms {
                assert!(zoom.at - cursor <= 2.8 + 1e-6, "{zooms:?}");
                for boundary in [zoom.at, zoom.at + zoom.duration] {
                    assert!(
                        !t.words
                            .iter()
                            .any(|w| w.start < boundary && boundary < w.end),
                        "switch inside a word at {boundary}"
                    );
                }
                cursor = zoom.at + zoom.duration;
            }
            assert!(p.duration() - cursor <= 2.8 + 1e-6, "{zooms:?}");
        }
    }

    #[test]
    fn cameras_line_up_despite_bleed_and_when_one_began_much_later() {
        // Two people talk in turns with irregular spurts; each microphone hears its own person
        // loud and the other at -15 dB.
        let len = SAMPLE_RATE as usize * 100;
        let (mut one, mut two) = (vec![0.0f32; len], vec![0.0f32; len]);
        let (mut t, mut seed, mut who) = (0.5f64, 7u64, 0);
        while t < 98.0 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let talk = 0.6 + (seed >> 33) as f64 / (1u64 << 31) as f64 * 2.5;
            let target = if who == 0 { &mut one } else { &mut two };
            for i in (t * SAMPLE_RATE as f64) as usize
                ..((t + talk) * SAMPLE_RATE as f64).min(len as f64) as usize
            {
                target[i] = ((i as f32) * 0.3).sin();
            }
            t += talk + 0.3 + (seed >> 40) as f64 / (1u64 << 24) as f64 * 0.9;
            who = 1 - who;
        }
        let mic_a: Vec<f32> = one.iter().zip(&two).map(|(x, y)| x + 0.18 * y).collect();
        // Microphone B started recording 1.5 s earlier, so every moment comes 1.5 s later in it.
        let mut mic_b = vec![0.0f32; (1.5 * SAMPLE_RATE as f64) as usize];
        mic_b.extend(one.iter().zip(&two).map(|(x, y)| 0.18 * x + y));
        assert!(
            (sync(&mic_a, &mic_b).0 - 1.5).abs() < 0.02,
            "{}",
            sync(&mic_a, &mic_b).0
        );
        // Camera 2 was switched on 37 s into the talk.
        let late: Vec<f32> = mic_a[37 * SAMPLE_RATE as usize..].to_vec();
        let (offset, sounds) = sync(&mic_a, &late);
        assert!(
            (offset + 37.0).abs() < 0.02 && sounds > ALIKE,
            "{offset} {sounds}"
        );
        assert!((sync(&late, &mic_a).0 - 37.0).abs() < 0.02);
        // Another talk is not in step with it anywhere.
        let mut other = mic_a.clone();
        other.reverse();
        assert!(!in_sync(&mic_a, &other), "{:?}", sync(&mic_a, &other));
    }

    /// Each speech recipe refuses a recording it cannot use (no picture, or no sound to
    /// transcribe) before it transcribes or saves anything.
    #[test]
    fn speech_recipes_refuse_unusable_recordings_before_any_work() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = crate::workspace::Workspace {
            root: dir.path().into(),
        };
        let make = |name: &str, input: &str| {
            let path = dir.path().join(name);
            let mut cmd = media::ffmpeg_command().unwrap();
            media::run(cmd.args(["-y", "-f", "lavfi", "-i", input]).arg(&path)).unwrap();
            path
        };
        let talk = make("talk.wav", "sine=d=1");
        let silent = make("silent.mp4", "color=s=64x36:d=1");
        let refusals = [
            (talk, "talk.wav is not a video"),
            (silent, "silent.mp4 has no audio to transcribe"),
        ];
        for (file, refusal) in refusals {
            for kind in [
                VideoKind::Podcast,
                VideoKind::Clips,
                VideoKind::TalkingHeadShort,
            ] {
                let mut req = super::super::EditRequest::new(kind);
                req.sources.push(file.clone());
                // No such model: code that transcribes first fails offline, not downloading one.
                req.transcribe = Some(crate::transcribe::TranscribeOptions {
                    provider: Some(crate::transcribe::Provider::Local),
                    model: Some("none".into()),
                    ..Default::default()
                });
                let mut job = Job {
                    ws: &ws,
                    req: &req,
                    style: crate::style::Style::default(),
                    report: super::super::EditReport::default(),
                    approve_pictures: &mut |q| Ok(q.credits),
                    cancel: Default::default(),
                };
                let result = match kind {
                    VideoKind::Podcast => podcast(&mut job, &mut |_| {}),
                    VideoKind::Clips => clips(&mut job, &mut |_| {}),
                    _ => talking_head(&mut job, &mut |_| {}),
                };
                let err = format!("{:#}", result.unwrap_err());
                assert!(err.contains(refusal), "{kind:?}: {err}");
                assert!(!dir.path().join("projects").exists(), "{kind:?} saved");
            }
        }
    }
}
