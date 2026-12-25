//! Recipes cut to music: vlog and B-roll montages, product promos, music and lyric videos.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::documentary::past_opening;
use super::moments::{self, Moments};
use super::speech::lay_explainer_visuals;
use super::{Job, add_captions, audio_track, edges, first_audio, pcm, place_audio, text_sfx};
use crate::analyze;
use crate::captions;
use crate::fix::Fix;
use crate::generate::{PictureLine, Stop};
use crate::graphics::Graphics;
use crate::media;
use crate::ops::{self, Op};
use crate::project::{
    Anim, AssetKind, AssetRole, Color, Item, KenBurns, Point, Project, TextPreset, TextStyle,
    TrackKind, Transition, TransitionKind, VideoKind, Word,
};
use crate::sfx::{self, Bed};
use crate::workspace::Workspace;

/// The beat grid of the music, or a steady 120 BPM grid when no beat is found.
fn grid(beats: &analyze::Beats, length: f64) -> (Vec<f64>, f64) {
    if beats.beats.len() >= 8 && beats.tempo > 0.0 {
        return (beats.beats.clone(), 60.0 / beats.tempo);
    }
    let step = 0.5;
    (
        (0..((length / step) as usize))
            .map(|i| i as f64 * step)
            .collect(),
        step,
    )
}

/// The number of beats per shot closest to `target` seconds.
fn beats_per_shot(spb: f64, target: f64, choices: &[usize]) -> usize {
    *choices
        .iter()
        .min_by(|a, b| {
            ((**a as f64 * spb) - target)
                .abs()
                .total_cmp(&((**b as f64 * spb) - target).abs())
        })
        .expect("choices are not empty")
}

/// Crossfade between vlog shots, in seconds.
const CROSSFADE: f64 = 0.3;
/// Whether shot `n` of a montage, counted from 0, comes in with a crossfade.
fn fades(kind: VideoKind, n: usize) -> bool {
    kind == VideoKind::Vlog && n > 0 && n.is_multiple_of(8)
}

/// Looks over the videos `ids`.
fn films(p: &Project, dir: &Path, ids: &[String]) -> Vec<Moments> {
    edges::by_fours(ids, |id| {
        let asset = p.asset(id).expect("a file of the project");
        Moments::of(&p.asset_path(dir, asset), asset.duration)
    })
}

/// Silence between one promo line leaving and the next arriving, in seconds.
const LINE_GAP: f64 = 0.05;

/// Where a `len`-second shot can start at or after `from` in a video of `duration` seconds without
/// a black frame in it; None when the rest of the video has no such place. Fades and slates are
/// black, and black on a beat looks like a fault.
pub(super) fn lit_run(path: &Path, from: f64, len: f64, duration: f64) -> Option<f64> {
    /// The frames beside the shot count too: rounding can show them.
    const BESIDE: f64 = 0.04;
    let mut at = from;
    while at + len <= duration - 0.05 + 1e-9 {
        let looked = ((at - BESIDE).max(0.0), at + len + BESIDE);
        match edges::black_until(path, looked.0, looked.1) {
            None => return Some(at),
            Some(end) => at = end.max(at) + BESIDE,
        }
    }
    None
}

/// Start and length of each promo line: line `i` starts on beat `8 i` and is gone `LINE_GAP`
/// before the next one arrives (the last one holds to `total`). The beat grid can be tighter
/// than the nominal tempo, so the next start, not `8 * spb`, ends a line.
fn promo_spans(grid: &[f64], spb: f64, n: usize, total: f64) -> Vec<(f64, f64)> {
    let starts: Vec<f64> = (0..n)
        .map(|i| {
            grid.get(i * 8)
                .copied()
                .unwrap_or(i as f64 * 8.0 * spb)
                .min(total - 0.5 * (n - i) as f64)
                // Music shorter than half a second per line would put a line before the start.
                .max(0.0)
        })
        .collect();
    (0..n)
        .map(|i| {
            let end = starts.get(i + 1).map_or(total, |s| s - LINE_GAP);
            (starts[i], end - starts[i])
        })
        .collect()
}

/// Splits `[0, length)` into shots that start and end on beats, `per_shot` beats long, starting
/// at the first downbeat when there is one.
fn shot_bounds(beats: &[f64], downbeats: &[f64], per_shot: usize, length: f64) -> Vec<(f64, f64)> {
    let first = downbeats
        .first()
        .copied()
        .filter(|d| *d < 4.0)
        .unwrap_or(0.0);
    let mut marks: Vec<f64> = vec![0.0];
    let from = beats.iter().position(|b| *b >= first - 1e-3).unwrap_or(0);
    marks.extend(
        beats[from..]
            .iter()
            .step_by(per_shot.max(1))
            .copied()
            .filter(|b| *b > 0.3 && *b < length - 0.3),
    );
    marks.push(length);
    marks.dedup_by(|a, b| (*a - *b).abs() < 0.3);
    marks.windows(2).map(|w| (w[0], w[1])).collect()
}

/// Parses LRC lyrics (`[mm:ss.xx] line`) into (time, text) pairs; None when the text has no timestamps.
fn parse_lrc(copy: &str) -> Option<Vec<(f64, String)>> {
    let re = regex::Regex::new(r"^\[(\d+):(\d+(?:\.\d+)?)\]\s*(.*)$").expect("valid regex");
    let lines: Vec<(f64, String)> = copy
        .lines()
        .filter_map(|l| {
            let c = re.captures(l.trim())?;
            let t = c[1].parse::<f64>().ok()? * 60.0 + c[2].parse::<f64>().ok()?;
            Some((t, c[3].trim().to_string()))
        })
        .collect();
    (!lines.is_empty()).then_some(lines)
}

/// Untimed copy covers the song in order; LRC keeps its timestamps, including blank-line gaps.
fn copy_lyrics(copy: &str, length: f64) -> Vec<(f64, String)> {
    if let Some(mut lines) = parse_lrc(copy) {
        lines.retain(|(t, _)| t.is_finite() && *t >= 0.0 && *t < length);
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        return lines;
    }
    let lines: Vec<&str> = copy
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines
        .iter()
        .enumerate()
        .map(|(i, text)| (i as f64 * length / lines.len() as f64, (*text).into()))
        .collect()
}

fn lyric_picture_lines(lines: &[(f64, String)], length: f64) -> Vec<PictureLine<'_>> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, (start, text))| {
            let end = lines.get(i + 1).map_or(length, |l| l.0).min(length);
            (!text.trim().is_empty() && end > *start).then_some(PictureLine {
                text,
                start: *start,
                end,
            })
        })
        .collect()
}

fn lay_pictures(
    p: &mut Project,
    lines: &[PictureLine<'_>],
    pictures: &[Option<String>],
) -> Result<()> {
    for (index, (line, picture)) in lines.iter().zip(pictures).enumerate() {
        if let Some(id) = picture {
            lay_explainer_visuals(
                p,
                std::slice::from_ref(id),
                &[(line.start, line.end)],
                None,
                Some((index, "broll")),
            )?;
        }
    }
    Ok(())
}

/// Lyric lines as caption pages, all in one size, words spread evenly across each line.
fn lyric_captions(p: &mut Project, lines: &[(f64, String)], length: f64) -> Result<usize> {
    if p.track_of_kind(TrackKind::Captions).is_none() {
        return Ok(0);
    }
    let ends = lines.iter().skip(1).map(|line| line.0).chain([length]);
    let lines: Vec<captions::Line> = (lines.iter().zip(ends))
        .map(|((from, text), end)| (*from, end.min(from + 6.0).min(length), text.trim()))
        .filter(|(from, to, text)| !text.is_empty() && to - from >= 0.3)
        .map(|(from, to, text)| {
            let step = (to - from) / text.split_whitespace().count() as f64;
            let words = text.split_whitespace().enumerate();
            let words = words.map(|(i, text)| Word {
                text: text.into(),
                start: from + i as f64 * step,
                end: from + (i as f64 + 0.9) * step,
                emphasis: false,
            });
            let words = words.collect();
            captions::Line { to, words }
        })
        .collect();
    let (size, pages) = captions::settle(p, |p, rows| Ok(captions::lyrics(p, &lines, rows)))?;
    let mut changes = captions::replacement_ops(p, pages)?;
    changes.push(Op::Set {
        path: "/captions/size".into(),
        value: serde_json::json!(size),
    });
    ops::apply_all(p, &changes)?;
    Ok(lines.len())
}

/// Cuts every shot that is long enough in two on the beat nearest to its middle. The second half
/// shows footage the edit has not used yet, or without any the same picture from closer. Returns
/// the new clips. The music, the length and everything over the picture stay.
pub(crate) fn cut_twice_as_often(
    ws: &Workspace,
    dir: &Path,
    stop: &Stop,
    p: &mut Project,
    beats: &[f64],
) -> Result<Vec<String>> {
    /// A shot shorter than this is over before anybody has seen it.
    const SHORT: f64 = 0.4;
    /// How much closer the same picture is.
    const CLOSER: f32 = 1.35;
    let shots: Vec<Item> = p.main().items.clone();
    // The videos in use, and what of each was shown.
    let mut ids: Vec<String> = Vec::new();
    for clip in shots.iter().filter_map(Item::clip) {
        let video = (p.asset(&clip.asset)).is_some_and(|asset| asset.kind == AssetKind::Video);
        if video && !ids.contains(&clip.asset) {
            ids.push(clip.asset.clone());
        }
    }
    let mut footage = films(p, dir, &ids);
    super::gate(stop)?;
    for item in &shots {
        let Some(clip) = item.clip() else { continue };
        if let Some(film) = ids.iter().position(|id| *id == clip.asset) {
            footage[film].shown(clip.src_in, clip.src_out(item.duration));
        }
    }
    let mut new = Vec::new();
    let mut turn = 0;
    for (i, item) in shots.iter().enumerate() {
        // Where two clips blend, the later one counts.
        let end = shots.get(i + 1).map_or(item.end(), |next| next.start);
        let middle = (item.start + end) / 2.0;
        let inside =
            (beats.iter()).filter(|beat| (item.start + SHORT..=end - SHORT).contains(*beat));
        let nearest = inside.min_by(|a, b| (**a - middle).abs().total_cmp(&(**b - middle).abs()));
        let Some(&at) = nearest else { continue };
        super::gate(stop)?;
        let track = Some(p.main().id.clone());
        let half = ops::apply(p, &Op::Split { at, track })?.items[0].clone();
        let length = p.item(&half).map_or(0.0, |item| item.duration);
        let beside = [Some(item), shots.get(i + 1)];
        let beside = |id: &str| {
            let mut clips = beside.iter().filter_map(|item| item.as_ref()?.clip());
            clips.any(|clip| clip.asset == id)
        };
        let found = (0..ids.len()).find_map(|k| {
            let k = (turn + k) % ids.len();
            if ids.len() >= 3 && beside(&ids[k]) {
                return None;
            }
            let film = &mut footage[k];
            Some((k, film.take(film.from, film.to, length)?))
        });
        let patch = match found {
            // What was set for the other file does not fit this one.
            Some((k, at)) => {
                turn = k + 1;
                serde_json::json!({
                    "asset": ids[k], "src_in": at, "speed": 1.0, "zooms": [], "focus": null,
                    "crop": null, "ken_burns": null, "mask": null, "key": null, "turn": 0,
                    "flip_x": false, "flip_y": false,
                })
            }
            None => serde_json::json!({
                "ken_burns": null,
                "zooms": [{ "at": 0.0, "duration": length, "scale": CLOSER, "ease": 0.0 }],
            }),
        };
        let item = half.clone();
        ops::apply(p, &Op::Patch { item, patch })?;
        new.push(half);
    }
    aim(ws, dir, stop, p, &new)?;
    Ok(new)
}

/// Aims those of `shots` that lose a lot of their picture in the shape of the video at what there is
/// to see in them. Returns when those start.
fn aim(
    ws: &Workspace,
    dir: &Path,
    stop: &Stop,
    p: &mut Project,
    shots: &[String],
) -> Result<Vec<f64>> {
    let cut: Vec<String> = (p.main().items.iter())
        .filter(|item| shots.contains(&item.id) && super::cuts_much(p, item))
        .map(|item| item.id.clone())
        .collect();
    let aims = crate::derive::aims(ws, dir, stop, p, &cut);
    let ops: Vec<Op> = (cut.iter().zip(aims))
        .filter_map(|(item, aim)| {
            Some(Op::Patch {
                item: item.clone(),
                patch: serde_json::json!({ "focus": aim? }),
            })
        })
        .collect();
    ops::apply_all(p, &ops)?;
    let starts = cut.iter().filter_map(|id| Some(p.item(id)?.start));
    Ok(starts.collect())
}

/// Music VeeCut makes, for a video nobody gave a song: as long as its lines take, or as the footage
/// lasts.
fn made_song(job: &mut Job, dir: &Path, visuals: &[PathBuf], lines: usize) -> Result<PathBuf> {
    /// How long a video cut to music is when nothing else says it, and with a lot of footage. Few
    /// people watch more of one on a phone.
    const MOST: f64 = 60.0;
    let bed = job.req.bed.unwrap_or(Bed::suits(job.req.kind));
    let beat = bed.beat();
    let seconds = if job.req.kind == VideoKind::Promo {
        (lines * 8 + 4) as f64 * beat
    } else {
        let shot = beats_per_shot(beat, 2.0, &[2, 4, 8]) as f64 * beat;
        let mut shots = 0.0;
        for visual in visuals {
            let info = media::probe(visual)?;
            shots += match info.kind {
                AssetKind::Video => ((info.duration - past_opening(info.duration)) / shot).max(1.0),
                _ => 1.0,
            }
            .floor();
        }
        if shots > 0.0 {
            (shots * shot).min(MOST)
        } else {
            MOST
        }
    };
    let file = sfx::bed(&dir.join("media"), bed, seconds.max(sfx::SHORTEST))?;
    let summary = format!("Music: {}", super::music_name(&file));
    job.report.summary.push(summary);
    Ok(file)
}

pub(super) fn edit(job: &mut Job, progress: &mut dyn FnMut(&str)) -> Result<()> {
    let kind = job.req.kind;
    let mut visuals: Vec<PathBuf> = Vec::new();
    let mut music = job.req.music.clone();
    for s in &job.req.sources {
        if media::probe(s)?.kind == AssetKind::Audio {
            music.get_or_insert_with(|| s.clone());
        } else {
            visuals.push(s.clone());
        }
    }
    visuals.extend(job.req.broll.iter().cloned());
    if music.is_none() && job.req.bed.is_none() {
        music = first_audio(&job.ws.root.join("my-sounds/music"));
    }
    let made = music.is_none();
    let make_pictures = job.req.picture_style.is_some()
        && visuals.is_empty()
        && matches!(kind, VideoKind::Promo | VideoKind::MusicVideo);
    let lines: Vec<String> = job
        .req
        .copy
        .as_deref()
        .unwrap_or("")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    // Its first line says more than the name of one of many clips. A lyric line does not.
    let line = lines.first().filter(|_| kind != VideoKind::MusicVideo);
    let name = match (&job.req.name, line) {
        (None, Some(line)) => super::named::from_line(line),
        (None, None) if kind == VideoKind::MusicVideo && visuals.len() > 1 => {
            super::video_name(music.as_deref(), kind)
        }
        _ => job.name(),
    };
    let canvas = job.canvas(30.0);
    let (dir, mut p) = job.start(&name, canvas)?;
    let music = match music {
        Some(music) => music,
        None => made_song(job, &dir, &visuals, lines.len())?,
    };
    let music_id = job.ws.add_asset(&mut p, &dir, &music, AssetRole::Music)?;
    let mut visual_ids = Vec::new();
    for v in &visuals {
        visual_ids.push(job.ws.add_asset(&mut p, &dir, v, AssetRole::Broll)?);
    }
    progress("Finding the beat");
    // The same beats that the timeline shows and that cuts are moved to later.
    let beats = crate::derive::beats(job.ws, &music)?;
    let music_len = p.asset(&music_id).map(|a| a.duration).unwrap_or(0.0);
    let (grid, spb) = grid(&beats, music_len);

    let length = match kind {
        // Each line holds two bars, plus a bar for the end card to land.
        VideoKind::Promo if !made => grid
            .get(lines.len() * 8 + 4)
            .copied()
            .unwrap_or((lines.len() as f64 * 8.0 + 4.0) * spb),
        _ => music_len,
    }
    .min(music_len);
    let per_shot = match kind {
        VideoKind::MusicVideo => beats_per_shot(spb, 1.5, &[1, 2, 4]),
        VideoKind::Promo => 4,
        _ => beats_per_shot(spb, 2.0, &[2, 4, 8]),
    };
    let bounds = shot_bounds(&grid, &beats.downbeats, per_shot, length);

    // Fill the shots with footage, each source range used once (Herk Edit Kit: every B-roll
    // scene once per video).
    let mut used = 0.0;
    if !visual_ids.is_empty() {
        progress("Looking for good shots");
        let mut lengths: Vec<f64> = bounds.iter().map(|(s, e)| e - s).collect();
        lengths.sort_by(f64::total_cmp);
        let usual = lengths.get(lengths.len() / 2).copied().unwrap_or(1.0);
        let videos: Vec<String> = (visual_ids.iter())
            .filter(|id| p.asset(id).is_some_and(|a| a.kind == AssetKind::Video))
            .cloned()
            .collect();
        let mut films = films(&p, &dir, &videos);
        job.gate()?;
        let film = |id: &String| videos.iter().position(|video| video == id);
        // A picture is shown once, a video as often as it has something new to show.
        let room: Vec<usize> = (visual_ids.iter())
            .map(|id| film(id).map_or(1, |film| films[film].holds(usual)))
            .collect();
        let order = moments::turns(&room, bounds.len());
        let mut shown = vec![0; visual_ids.len()];
        let mut ops = Vec::new();
        for (n, (&next, &(s, e))) in order.iter().zip(&bounds).enumerate() {
            let len = e - s + if fades(kind, n + 1) { CROSSFADE } else { 0.0 };
            // Its shots are spread over the whole file, the liveliest moment of each part.
            let visits = order.iter().filter(|turn| **turn == next).count() as f64;
            let part = |visit: usize, film: &Moments| {
                let from = film.from.min((film.to - len).max(0.0));
                from + (film.to - from) * visit as f64 / visits
            };
            let turn = shown[next];
            shown[next] += 1;
            let found = match film(&visual_ids[next]) {
                None => Some((next, 0.0)),
                Some(k) => {
                    let film = &mut films[k];
                    let (from, to) = (part(turn, film), part(turn + 1, film));
                    let whole = (part(0, film), film.to);
                    let at = film.take(from, to.max(from + len), len);
                    let at = at.or_else(|| film.take(whole.0, whole.1, len));
                    at.map(|at| (next, at))
                }
            };
            // Where a file is black after all, another one has a shot to spare.
            let found = found.or_else(|| {
                let mut others = visual_ids.iter().enumerate();
                others.find_map(|(other, id)| {
                    let film = &mut films[film(id)?];
                    Some((other, film.take(film.from, film.to, len)?))
                })
            });
            let Some((next, src_in)) = found else { break };
            ops.push(Op::AddClip {
                asset: visual_ids[next].clone(),
                track: Some("main".into()),
                start: None,
                index: None,
                src_in,
                duration: Some(e - s),
                frame: None,
                volume: None,
                duck: None,
            });
        }
        ops::apply_all(&mut p, &ops)?;
        let ids: Vec<String> = p.main().items.iter().map(|i| i.id.clone()).collect();
        for (n, id) in ids.iter().enumerate() {
            let mut patch = serde_json::json!({ "muted": true });
            let asset = p.item(id).and_then(|item| p.asset(&item.clip()?.asset));
            if asset.is_some_and(|asset| asset.kind == AssetKind::Image) {
                let (a, b) = if n % 2 == 0 {
                    (Point::new(0.45, 0.5), Point::new(0.55, 0.5))
                } else {
                    (Point::new(0.55, 0.48), Point::new(0.45, 0.52))
                };
                patch["ken_burns"] = serde_json::to_value(KenBurns {
                    from_scale: 1.0,
                    to_scale: 1.1,
                    from_focus: Some(a),
                    to_focus: Some(b),
                    smooth: false,
                    phase: [0.0, 1.0],
                })?;
            }
            if n + 1 == ids.len() {
                patch["fade_out"] = serde_json::json!(0.8);
            }
            ops::apply(
                &mut p,
                &Op::Patch {
                    item: id.clone(),
                    patch,
                },
            )?;
        }
        let fade = Transition {
            kind: TransitionKind::Crossfade,
            duration: CROSSFADE,
        };
        for (_, id) in (ids.iter().enumerate()).filter(|(n, _)| fades(kind, *n)) {
            let change = ops::one_cut(&p, id, Some(&fade));
            ops::apply_all(&mut p, &change.ops)?;
        }
        let cut = aim(job.ws, &dir, &job.cancel, &mut p, &ids)?;
        if !cut.is_empty() {
            let shots = super::at_clocks(&cut);
            job.report.check(
                format!("A lot is cut off {shots}. Check that nothing important is missing."),
                Fix::ShowWhole,
            );
        }
        used = p.duration();
        if used < length - 0.5 && !made {
            job.report.review.push(format!(
                "Your clips end at {}, and the song goes on to {}. Add more clips to fill it.",
                super::clock(used),
                super::clock(length)
            ));
        }
    }
    let total = if used > 0.0 { used } else { length };

    // Music under everything, full level: there is no voice to duck under.
    let track = audio_track(&mut p, "music", "Music")?;
    let clip = place_audio(&mut p, &track, &music_id, 0.0, 0.0, total, 1.0, false)?;
    ops::apply(
        &mut p,
        &Op::Patch {
            item: clip,
            patch: serde_json::json!({ "fade_out": 1.5f64.min(total / 4.0) }),
        },
    )?;

    match kind {
        VideoKind::Promo => {
            let spans = promo_spans(&grid, spb, lines.len(), total);
            if make_pictures {
                let picture_lines: Vec<_> = lines
                    .iter()
                    .zip(&spans)
                    .map(|(text, &(start, duration))| PictureLine {
                        text,
                        start,
                        end: start + duration,
                    })
                    .collect();
                let topic = picture_lines.first().map_or("", |line| line.text);
                let pictures = job.pictures(&dir, &mut p, &picture_lines, topic, progress)?;
                lay_pictures(&mut p, &picture_lines, &pictures)?;
            }
            // One writing and one size for all of them. The last stands there as the end card.
            let size = crate::actions::promo_size(&lines, &p.canvas);
            for (n, (line, &(start, duration))) in lines.iter().zip(&spans).enumerate() {
                let last = n + 1 == lines.len();
                let (preset, own) = match last {
                    true => (TextPreset::Cta, Graphics::preset_style(TextPreset::Title)),
                    false => (TextPreset::Title, TextStyle::default()),
                };
                let style = TextStyle {
                    size: Some(size),
                    background: last.then_some(Color::BLACK.with_alpha(0)),
                    ..own
                };
                let anim = if n % 2 == 0 { Anim::Pop } else { Anim::SlideUp };
                ops::apply(
                    &mut p,
                    &Op::AddText {
                        text: line.clone(),
                        start,
                        duration,
                        preset,
                        position: None,
                        style: Some(style),
                        anim_in: Some(anim),
                        anim_out: Some(Anim::Fade),
                        track: None,
                    },
                )?;
            }
            job.report
                .summary
                .push(format!("{} lines of copy, two bars each", lines.len()));
        }
        VideoKind::Vlog => {
            if let Some(title) = lines.first() {
                ops::apply(
                    &mut p,
                    &Op::AddText {
                        text: title.clone(),
                        start: 0.0,
                        duration: (8.0 * spb).min(total),
                        preset: TextPreset::Title,
                        position: None,
                        style: None,
                        anim_in: Some(Anim::Fade),
                        anim_out: Some(Anim::Fade),
                        track: None,
                    },
                )?;
            }
        }
        VideoKind::MusicVideo => {
            let lyrics = if make_pictures {
                job.req
                    .copy
                    .as_deref()
                    .filter(|copy| !copy.trim().is_empty())
                    .map(|copy| copy_lyrics(copy, total))
            } else {
                job.req.copy.as_deref().and_then(parse_lrc)
            };
            match lyrics {
                Some(l) => {
                    if make_pictures {
                        let picture_lines = lyric_picture_lines(&l, total);
                        let topic = picture_lines.first().map_or("", |line| line.text);
                        let pictures =
                            job.pictures(&dir, &mut p, &picture_lines, topic, progress)?;
                        lay_pictures(&mut p, &picture_lines, &pictures)?;
                    }
                    super::find_picture_faces(job, &mut p)?;
                    let n = lyric_captions(&mut p, &l, total)?;
                    job.report.summary.push(format!("{n} timed lyric lines"));
                }
                // Nobody sings in the music VeeCut makes.
                None if sfx::bed_beats(&music).is_some() && !make_pictures => {}
                None => match pcm(&p, &dir, &music_id)
                    .and_then(|samples| job.transcript(&dir, &p, &music_id, &samples, progress))
                {
                    Ok(t) if !t.words.is_empty() => {
                        if make_pictures {
                            let sentences = crate::generate::picture_sentences(&t);
                            let picture_lines: Vec<_> = sentences
                                .iter()
                                .filter(|s| !s.text.trim().is_empty() && s.end.min(total) > s.start)
                                .map(|s| PictureLine {
                                    text: &s.text,
                                    start: s.start,
                                    end: s.end.min(total),
                                })
                                .collect();
                            let topic = picture_lines.first().map_or("", |line| line.text);
                            let pictures =
                                job.pictures(&dir, &mut p, &picture_lines, topic, progress)?;
                            lay_pictures(&mut p, &picture_lines, &pictures)?;
                        }
                        add_captions(job, &mut p, std::slice::from_ref(&t))?;
                    }
                    Ok(_) | Err(_) => {
                        if make_pictures {
                            let sections = shot_bounds(&grid, &beats.downbeats, 32, total);
                            let track = super::speech::stem(&music);
                            let prompts: Vec<_> = sections
                                .iter()
                                .enumerate()
                                .map(|(i, _)| {
                                    format!("{name}, track {track}, musical section {}", i + 1)
                                })
                                .collect();
                            let picture_lines: Vec<_> = prompts
                                .iter()
                                .zip(&sections)
                                .map(|(text, &(start, end))| PictureLine { text, start, end })
                                .collect();
                            let pictures =
                                job.pictures(&dir, &mut p, &picture_lines, &track, progress)?;
                            lay_pictures(&mut p, &picture_lines, &pictures)?;
                        }
                        job.report.check(
                            "There are no lyrics: VeeCut heard no clear singing. You can add them with their times.",
                            Fix::Lyrics,
                        );
                    }
                },
            }
        }
        _ => {}
    }
    job.report.summary.push(format!(
        "Cut to the beat, a new shot every {}",
        super::count(per_shot, "beat")
    ));
    text_sfx(job, &dir, &mut p)?;
    job.finish(&dir, &mut p, progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::ItemBody;

    #[test]
    fn shots_land_on_beats() {
        let beats: Vec<f64> = (0..40).map(|i| 0.25 + i as f64 * 0.5).collect();
        let downbeats: Vec<f64> = beats.iter().step_by(4).copied().collect();
        let shots = shot_bounds(&beats, &downbeats, 4, 12.0);
        assert_eq!(shots.first().unwrap().0, 0.0);
        assert_eq!(shots.last().unwrap().1, 12.0);
        for (s, _) in shots.iter().skip(1) {
            assert!(
                beats.iter().any(|b| (b - s).abs() < 1e-9),
                "shot starts on a beat: {s}"
            );
        }
        assert_eq!(beats_per_shot(0.5, 2.0, &[2, 4, 8]), 4);
    }

    #[test]
    fn lrc_parses_and_spreads_words() {
        let lines =
            parse_lrc("[00:01.00] hello there\n[00:03.50] second line here\nno stamp").unwrap();
        assert_eq!(lines.len(), 2);
        assert!((lines[1].0 - 3.5).abs() < 1e-9);
        assert!(parse_lrc("plain words").is_none());
        let mut p = Project::new(
            "t",
            VideoKind::MusicVideo,
            crate::project::Canvas::vertical(),
        );
        assert_eq!(lyric_captions(&mut p, &lines, 6.0).unwrap(), 2);
        let cap = &p.tracks[3].items[1];
        assert!((cap.start - 3.5).abs() < 1e-9 && (cap.duration - 2.5).abs() < 1e-9);
    }

    #[test]
    fn promo_lines_end_before_the_next_starts() {
        // The detected grid is tighter (0.4 s) than the nominal 0.5 s per beat.
        let grid: Vec<f64> = (0..60).map(|i| 0.2 + i as f64 * 0.4).collect();
        let spans = promo_spans(&grid, 0.5, 3, 12.0);
        assert_eq!(spans.len(), 3);
        for w in spans.windows(2) {
            assert!(w[0].0 + w[0].1 < w[1].0, "{w:?} overlap");
        }
        let (s, d) = spans[2];
        assert!(
            (s + d - 12.0).abs() < 1e-9,
            "the last line holds to the end"
        );
    }

    #[test]
    fn picture_lyrics_keep_timestamps_gaps_and_plain_copy_order() {
        let lyrics = copy_lyrics(
            "[00:08.00] Last line\n[00:01.25] First line\n[00:04.00]\n[00:05.50] Middle line",
            12.0,
        );
        let pictures = lyric_picture_lines(&lyrics, 12.0);
        assert_eq!(
            pictures
                .iter()
                .map(|l| (l.text, l.start, l.end))
                .collect::<Vec<_>>(),
            [
                ("First line", 1.25, 4.0),
                ("Middle line", 5.5, 8.0),
                ("Last line", 8.0, 12.0),
            ],
        );
        let lyrics = copy_lyrics(" First line \n\nMiddle line\n Last line ", 12.0);
        let pictures = lyric_picture_lines(&lyrics, 12.0);
        assert_eq!(
            pictures
                .iter()
                .map(|l| (l.text, l.start, l.end))
                .collect::<Vec<_>>(),
            [
                ("First line", 0.0, 4.0),
                ("Middle line", 4.0, 8.0),
                ("Last line", 8.0, 12.0),
            ],
        );
        let grid: Vec<_> = (0..96).map(|i| i as f64 * 0.5).collect();
        let downbeats: Vec<_> = grid.iter().step_by(4).copied().collect();
        assert_eq!(
            shot_bounds(&grid, &downbeats, 32, 40.0),
            [(0.0, 16.0), (16.0, 32.0), (32.0, 40.0)],
            "instrumental pictures hold eight bars",
        );
    }

    #[test]
    fn promo_picture_failure_keeps_its_gap_and_music_length() {
        use crate::project::{Asset, Canvas};

        let mut p = Project::new("promo", VideoKind::Promo, Canvas::vertical());
        for (id, kind, duration) in [
            ("first", AssetKind::Image, 0.0),
            ("last", AssetKind::Image, 0.0),
            ("song", AssetKind::Audio, 12.0),
        ] {
            p.assets.push(Asset {
                id: id.into(),
                path: format!("{id}.test").into(),
                kind,
                role: if kind == AssetKind::Audio {
                    AssetRole::Music
                } else {
                    AssetRole::Broll
                },
                duration,
                width: if kind == AssetKind::Audio { 0 } else { 640 },
                height: if kind == AssetKind::Audio { 0 } else { 360 },
                fps: 30.0,
                has_audio: kind == AssetKind::Audio,
            });
        }
        let track = audio_track(&mut p, "music", "Music").unwrap();
        place_audio(&mut p, &track, "song", 0.0, 0.0, 12.0, 1.0, false).unwrap();
        let spans = promo_spans(&[], 0.5, 3, 12.0);
        let lines: Vec<_> = ["First", "Failed", "Last"]
            .iter()
            .zip(&spans)
            .map(|(text, &(start, duration))| PictureLine {
                text,
                start,
                end: start + duration,
            })
            .collect();
        lay_pictures(
            &mut p,
            &lines,
            &[Some("first".into()), None, Some("last".into())],
        )
        .unwrap();
        let clips = &p.tracks.iter().find(|t| t.id == "broll").unwrap().items;
        assert_eq!(clips.len(), 2);
        assert_eq!(
            (clips[0].start, clips[0].end()),
            (lines[0].start, lines[0].end)
        );
        assert_eq!(
            (clips[1].start, clips[1].end()),
            (lines[2].start, lines[2].end)
        );
        assert!(clips.iter().all(|i| match &i.body {
            ItemBody::Clip(c) => c.ken_burns.is_some() && c.muted,
            _ => false,
        }));
        assert!(
            p.main().items.is_empty(),
            "failed lines must not collapse on the main track"
        );
        assert_eq!(p.duration(), 12.0);
    }
}
