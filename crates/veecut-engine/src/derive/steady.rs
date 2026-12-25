//! Takes the shake out of a hand-held shot.

use anyhow::{Result, bail, ensure};

use super::frames::Video;
use super::made::{self, Tool};
use super::shake::{Move, shake, shots, small, smooth, watch};
use super::warp::{View, redraw};
use super::{Job, Made, Shot, Strength, TimeMap, unwound};
use crate::actions::NothingToDo;
use crate::project::{FaceSample, Project};

/// Corrections a second that are kept with the file, to know where a face went.
const WAY_RATE: f64 = 5.0;

/// Less shake than this (see [`shake`]) nobody sees: a camera on a tripod measures up to 0.16,
/// one in a calm hand from 0.24.
const CALM: f64 = 0.2;

impl Strength {
    /// Seconds a camera move is smoothed over, and how much closer the picture may get for it.
    fn steadies(self) -> (f64, f64) {
        match self {
            Strength::Light => (0.25, 1.06),
            Strength::Medium => (0.7, 1.12),
            Strength::Strong => (2.0, 1.25),
        }
    }
}

/// Steadies a clip. The picture moves a little closer to hide the edges, only as much as the
/// worst frame needs. Without a strength a steadied clip goes back to how it was filmed.
pub fn steady(
    job: &mut Job,
    project: &Project,
    item: &str,
    strength: Option<Strength>,
) -> Result<Made> {
    let is_steady = |tool: &Tool| matches!(tool, Tool::Steady { .. });
    let old = unwound(job, project, item, is_steady)?;
    let mut next = match old {
        Some((next, _)) => next,
        None if strength.is_none() => {
            bail!(NothingToDo("This clip is as it was filmed.".into()))
        }
        None => project.clone(),
    };
    let done = |next: &Project, said: String| -> Result<Made> {
        Ok(Made {
            said,
            items: vec![item.into()],
            moved: TimeMap::default(),
            project: made::checked(project, next)?,
        })
    };
    let Some(strength) = strength else {
        return done(&next, "The clip is as it was filmed again".into());
    };
    let shot = Shot::of(&next, job.dir, item)?;
    shot.plays()?;
    ensure!(shot.shows(), "A sound cannot shake.");
    shot.no_cut_out(&next)?;
    let tool = Tool::Steady {
        strength,
        before: 0.0,
        after: 0.0,
        zoom: 1.0,
        way: Vec::new(),
    };
    let role = shot.asset.role;
    let wide = shot.wider(&next);
    let asset = made::make(job, &mut next, &wide, tool, role, |job, out, _| {
        let video = Video::open(&wide.file, project.canvas.fps)?;
        let count = video.count(wide.to - wide.from);
        let size = small(&video);
        let measure = |job: &mut Job, video: &Video, from: f64| -> Result<Vec<Vec<Move>>> {
            let steps = watch(job, video, from, count, |_, _, _| ())?;
            Ok(shots(steps.into_iter().map(|(step, ())| step)))
        };
        let moves = job.part((0.0, 0.1), |job| measure(job, &video, wide.from))?;
        let before = shake(&moves, video.fps, size);
        if before <= CALM {
            bail!(NothingToDo("This shot is steady already.".into()));
        }
        let scale = video.width as f64 / size.0 as f64;
        let whole = (video.width, video.height);
        let mut fix: Vec<Move> = moves
            .iter()
            .flat_map(|moves| corrections(moves, video.fps, whole, scale, strength))
            .collect();
        // As close as the frames of the clip need. The spare ones around them make do with it.
        let frame = |t: f64| (((t - wide.from) * video.fps).round() as usize).min(count);
        let clip = frame(shot.from)..frame(shot.to);
        let zoom = fix[clip]
            .iter()
            .map(|m| closer(*m, whole))
            .fold(1.0, f64::max);
        for fix in &mut fix {
            let share = fits(*fix, whole, zoom);
            *fix = fix.map(|v| v * share);
        }
        job.part((0.1, 0.9), |job| {
            redraw(job, &wide, &video, out, whole, |i| through(fix[i], zoom))
        })?;
        // Measured on what was made, not on what was planned.
        let made = Video::open(out, project.canvas.fps)?;
        let after = job.part((0.9, 1.0), |job| measure(job, &made, 0.0))?;
        let after = shake(&after, video.fps, size);
        ensure!(
            after < before * 0.8,
            "This shot has too little to hold on to, so it cannot be steadied."
        );
        let apart = ((video.fps / WAY_RATE).round() as usize).max(1);
        Ok(Tool::Steady {
            strength,
            before,
            after,
            zoom,
            way: fix.iter().step_by(apart).copied().collect(),
        })
    })?;
    let Some(Tool::Steady {
        before,
        after,
        zoom,
        way,
        ..
    }) = super::made_from(&next, job.dir, &asset).map(|made| made.tool)
    else {
        bail!("the steady clip lost its record");
    };
    let (w, h) = (f64::from(shot.asset.width), f64::from(shot.asset.height));
    let face = |face: FaceSample| {
        let i = (face.t - wide.from) / (wide.to - wide.from) * way.len() as f64;
        let Some(fix) = way.get((i.max(0.0) as usize).min(way.len().saturating_sub(1))) else {
            return face;
        };
        let middle = (
            f64::from(face.x + face.w / 2.0),
            f64::from(face.y + face.h / 2.0),
        );
        let (x, y) = fix.apply((middle.0 - 0.5) * w, (middle.1 - 0.5) * h);
        let bigger = (zoom * fix.grow.exp()) as f32;
        let (fw, fh) = (face.w * bigger, face.h * bigger);
        FaceSample {
            x: (x * zoom / w + 0.5) as f32 - fw / 2.0,
            y: (y * zoom / h + 0.5) as f32 - fh / 2.0,
            w: fw,
            h: fh,
            ..face
        }
    };
    let time = |t| t - wide.from;
    made::keep_known(job, &mut next, &wide, &asset, true, time, face)?;
    let clip = shot.clip_in(&mut next)?;
    clip.asset = asset;
    clip.src_in = time(shot.from);
    let less = (100.0 * (1.0 - after / before)).round().max(0.0);
    let crop = (100.0 * (zoom - 1.0)).round();
    done(
        &next,
        format!("Took out {less}% of the shake. The picture is {crop}% closer"),
    )
}

/// What to do to each frame of a shot so the camera glides: the move from where it was to where it
/// should have been, in pixels of the video.
fn corrections(
    moves: &[Move],
    fps: f64,
    size: (usize, usize),
    scale: f64,
    strength: Strength,
) -> Vec<Move> {
    let (glide, most) = strength.steadies();
    let mut at = Move::default();
    let mut path = vec![at];
    for step in moves {
        at = at.with(*step, |a, b| a + b);
        path.push(at);
    }
    for at in &mut path {
        at.x *= scale;
        at.y *= scale;
    }
    let fix: Vec<Move> = smooth(&path, glide * fps)
        .iter()
        .zip(&path)
        .map(|(to, from)| to.with(*from, |a, b| a - b))
        .collect();
    // Where the picture would have to get too close, less is corrected, and gradually, so nobody
    // sees where that starts.
    let share: Vec<f64> = fix.iter().map(|&m| fits(m, size, most)).collect();
    if share.iter().all(|s| *s == 1.0) {
        return fix;
    }
    let reach = (fps * 0.5).ceil() as usize;
    let near = |v: &[f64], i: usize| -> std::ops::Range<usize> {
        i.saturating_sub(reach)..(i + reach + 1).min(v.len())
    };
    let least: Vec<f64> = (0..share.len())
        .map(|i| share[near(&share, i)].iter().copied().fold(1.0, f64::min))
        .collect();
    (0..fix.len())
        .map(|i| {
            let window = &least[near(&least, i)];
            let share = window.iter().sum::<f64>() / window.len() as f64;
            fix[i].map(|v| v * share)
        })
        .collect()
}

/// How much of a correction, up to 1, can be made without getting closer than `most`.
fn fits(fix: Move, size: (usize, usize), most: f64) -> f64 {
    if closer(fix, size) <= most + 1e-9 {
        return 1.0;
    }
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let half = (low + high) / 2.0;
        if closer(fix.map(|v| v * half), size) <= most {
            low = half;
        } else {
            high = half;
        }
    }
    low
}

/// How much closer the picture has to be so a corrected frame still fills it.
fn closer(fix: Move, (w, h): (usize, usize)) -> f64 {
    let (half_w, half_h) = (w as f64 / 2.0 - 1.0, h as f64 / 2.0 - 1.0);
    let view = through(fix, 1.0);
    let (sin, cos) = (view.turn.sin().abs(), view.turn.cos().abs());
    let need = |half: f64, off: f64, wide: f64| {
        let room = half - off.abs();
        if room <= 0.0 {
            f64::INFINITY
        } else {
            view.scale * wide / room
        }
    };
    need(half_w, view.x, cos * half_w + sin * half_h)
        .max(need(half_h, view.y, cos * half_h + sin * half_w))
        .max(1.0)
}

/// The window that shows a frame moved by `fix` and then made `zoom` times larger.
fn through(fix: Move, zoom: f64) -> View {
    // The move undone: turn and scale back, from the corrected middle.
    let back = Move {
        x: 0.0,
        y: 0.0,
        turn: -fix.turn,
        grow: -fix.grow,
    };
    let (x, y) = back.apply(-fix.x, -fix.y);
    View {
        x,
        y,
        turn: -fix.turn,
        scale: (-fix.grow).exp() / zoom,
    }
}
