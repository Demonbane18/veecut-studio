//! Where the person or the action is over time, and a crop that follows it into a new shape.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::json;

use super::frames::Video;
use super::made::{self, MadeFrom, Tool};
use super::shake::{Move, Plane, Step, watch};
use super::warp::{View, redraw};
use super::{Job, Made, Shot, TimeMap, made_from, unwound};
use crate::actions::NothingToDo;
use crate::analyze;
use crate::generate::Stop;
use crate::ops::Op;
use crate::project::{Asset, Clip, FaceSample, Fit, Item, Point, Project, Rect};
use crate::workspace::Workspace;

/// What the crop is aimed at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Seen {
    Face,
    /// No face, so what moves and what stands out by its colour.
    Action,
    /// Nothing moves and nobody is there.
    Nothing,
}

/// Where to look in a clip over time.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Subject {
    pub seen: Seen,
    /// Seconds of the clip's file, and the middle of the subject in fractions of its picture.
    pub path: Vec<(f64, Point)>,
}

/// Seconds between two looks.
const STEP: f64 = 0.25;

/// Finds what a clip is about: the face, from the project's face boxes when it has them, or else
/// the action. The path is as it was seen, not yet smoothed.
pub fn subject(job: &mut Job, project: &Project, item: &str) -> Result<Subject> {
    let shot = Shot::of(project, job.dir, item)?;
    shot.plays()?;
    ensure!(shot.shows(), "A sound has no picture.");
    look(job, project, &shot, shape(project, &shot))
}

/// The point each of `items` is best framed around, without following anything: None where nobody
/// and nothing stands out, or when it was stopped.
pub(crate) fn aims(
    ws: &Workspace,
    dir: &Path,
    stop: &Stop,
    project: &Project,
    items: &[String],
) -> Vec<Option<Point>> {
    crate::recipes::by_fours(items, |item| {
        let mut job = Job {
            ws,
            dir,
            stop,
            progress: &mut |_| {},
        };
        let found = subject(&mut job, project, item).ok()?;
        let middle = |of: fn(&Point) -> f32| {
            let mut all: Vec<f32> = found.path.iter().map(|(_, point)| of(point)).collect();
            all.sort_by(f32::total_cmp);
            all.get(all.len() / 2).copied()
        };
        let seen = found.seen != Seen::Nothing;
        seen.then(|| Some(Point::new(middle(|p| p.x)?, middle(|p| p.y)?)))?
    })
}

/// Where a recording of a screen is worked on between two of its seconds: at the pointer, or where
/// something is typed or opens. None when nothing changes there or in the seconds before.
pub(crate) fn on_screen(file: &Path, (from, to): (f64, f64)) -> Result<Option<Point>> {
    const RATE: f64 = 8.0;
    const SIZE: (usize, usize) = (160, 90);
    /// Pixels along one side of a spot, about as large as a button.
    const SPOT: usize = 10;
    /// Seconds before and after that say what changes all the time: the speaker in a corner.
    const AROUND: f64 = 5.0;
    /// More than this of the picture is another page.
    const PAGE: f64 = 0.05;
    let start = (from - AROUND).max(0.0);
    let count = ((to + AROUND - start) * RATE).ceil() as usize + 1;
    let (w, h) = SIZE;
    let (columns, rows) = (w / SPOT, h / SPOT);
    let mut video = Video::open(file, RATE)?;
    video.fps = RATE;
    let mut pictures = video.read_small(start, count, SIZE)?;
    let (mut old, mut new) = (vec![0u8; w * h], vec![0u8; w * h]);
    pictures.next(&mut old)?;
    // For every spot, how often something changes in it near the moment and how often altogether,
    // and where in it. How much changes says little: a pointer is smaller than any letter.
    let mut spots = vec![(0.0, 0.0); columns * rows];
    let mut places = vec![(0.0, 0.0, 0.0); columns * rows];
    let (looks, mut weights) = ((count - 1) as f64, 0.0);
    for look in 1..count {
        pictures.next(&mut new)?;
        let t = start + look as f64 / RATE;
        // The pointer stays where it went last, so what happened before counts, less and less.
        let weight = match t {
            t if t > to => 0.0,
            t if t < from => (2.0 * (t - from)).exp(),
            _ => 1.0,
        };
        weights += weight;
        let moved: Vec<usize> = (0..w * h)
            .filter(|&i| old[i].abs_diff(new[i]) > 14)
            .collect();
        if (moved.len() as f64) < PAGE * (w * h) as f64 {
            let mut hit = vec![false; spots.len()];
            for i in moved {
                let (x, y) = (i % w, i / w);
                let spot = y / SPOT * columns + x / SPOT;
                hit[spot] = true;
                let place = &mut places[spot];
                *place = (
                    place.0 + weight,
                    place.1 + weight * x as f64,
                    place.2 + weight * y as f64,
                );
            }
            for (spot, _) in spots.iter_mut().zip(hit).filter(|(_, hit)| *hit) {
                *spot = (spot.0 + weight, spot.1 + 1.0);
            }
        }
        std::mem::swap(&mut old, &mut new);
    }
    let busy = |spot: usize| spots[spot].0 / weights - spots[spot].1 / looks;
    let best = (0..spots.len()).max_by(|a, b| busy(*a).total_cmp(&busy(*b)));
    Ok(best.filter(|best| busy(*best) > 0.02).map(|best| {
        let (much, x, y) = places[best];
        let part = |sum: f64, size: usize| ((sum / much + 0.5) / size as f64) as f32;
        Point::new(part(x, w), part(y, h))
    }))
}

fn look(job: &mut Job, project: &Project, shot: &Shot, shape: f64) -> Result<Subject> {
    let (from, to) = (shot.from, shot.to);
    let part = part(&shot.clip);
    // What the clip's own crop leaves out is not on screen.
    let shown = |f: &FaceSample| {
        let (x, y) = (f.x + f.w / 2.0, f.y + f.h / 2.0);
        (part.x..=part.x + part.w).contains(&x) && (part.y..=part.y + part.h).contains(&y)
    };
    // Faces are looked for twice a second.
    let enough = |faces: &[FaceSample]| faces.len() as f64 >= ((to - from) * 0.6).max(1.0);
    let mut faces: Vec<FaceSample> = project
        .faces
        .get(&shot.asset.id)
        .into_iter()
        .flatten()
        .filter(|f| f.t >= from - 0.5 && f.t <= to + 0.5)
        .copied()
        .collect();
    if !enough(&faces) {
        faces = analyze::face_track(&shot.file, (from, to))?;
    }
    faces.retain(shown);
    job.check()?;
    if enough(&faces) {
        let mut path: Vec<(f64, Point)> = faces
            .iter()
            .map(|f| (f.t, Point::new(f.x + f.w / 2.0, f.y + f.h / 2.0)))
            .collect();
        steady_middle(&mut path);
        return Ok(Subject {
            seen: Seen::Face,
            path,
        });
    }
    action(job, project, shot, shape)
}

/// Takes the median of every five points, so one wrong detection does not pull the crop away.
fn steady_middle(path: &mut [(f64, Point)]) {
    let seen: Vec<Point> = path.iter().map(|p| p.1).collect();
    let median = |i: usize, of: fn(&Point) -> f32| {
        // Fewer at the ends, evenly on both sides.
        let reach = i.min(seen.len() - 1 - i).min(2);
        let mut near: Vec<f32> = seen[i - reach..=i + reach].iter().map(of).collect();
        near.sort_by(f32::total_cmp);
        near[reach]
    };
    for (i, (_, point)) in path.iter_mut().enumerate() {
        *point = Point::new(median(i, |p| p.x), median(i, |p| p.y));
    }
}

/// Columns and rows the action is counted in.
const BINS: usize = 48;
/// How much there is to see in each column and each row of a picture.
type Profile = [[f32; BINS]; 2];

/// Follows what moves once the camera's own move is taken out, and what stands out by its colour.
fn action(job: &mut Job, project: &Project, shot: &Shot, shape: f64) -> Result<Subject> {
    let part = part(&shot.clip);
    let video = Video::open(&shot.file, project.canvas.fps)?;
    let count = video.count(shot.to - shot.from);
    let moving = watch(job, &video, shot.from, count, |step, a, b| {
        let moved = match step {
            Step::Moved(moved) => moved,
            Step::Unclear => Move::default(),
            // All of the picture changes, which says nothing.
            Step::Cut => return [[0f32; BINS]; 2],
        };
        changes(
            moved,
            &a[a.len().min(2) - 1],
            &b[b.len().min(2) - 1],
            a[0].w,
            part,
        )
    })?;
    let each = ((video.fps * STEP).round() as usize).max(1);
    let mut steps: Vec<Profile> = moving
        .chunks(each)
        .map(|some| {
            let mut sum = [[0f32; BINS]; 2];
            for (_, one) in some {
                for (sum, one) in sum.as_flattened_mut().iter_mut().zip(one.as_flattened()) {
                    *sum += one / some.len() as f32;
                }
            }
            sum
        })
        .collect();
    let total = |step: &Profile| step[0].iter().sum::<f32>();
    // Less than one step of brightness on a thirtieth of the picture is no action.
    let busiest = steps.iter().map(total).fold(0.03, f32::max);
    let mut pictures = video.read_colours(shot.from, video.fps / each as f64, steps.len(), BINS)?;
    let mut cells = vec![0; BINS * BINS * 3];
    for step in &mut steps {
        job.check()?;
        pictures.next(&mut cells)?;
        // A step with little going on has little to say.
        let weight = (total(step) / busiest * 4.0).min(1.0) / total(step).max(1e-6);
        for (sum, colour) in step
            .as_flattened_mut()
            .iter_mut()
            .zip(colours(&cells, part).as_flattened())
        {
            *sum = *sum * weight + colour;
        }
    }
    if steps.iter().all(|step| total(step) < 0.1) {
        return Ok(Subject {
            seen: Seen::Nothing,
            path: vec![(shot.from, Point::CENTER)],
        });
    }
    let (share_x, share_y) = shares(&shot.asset, part, shape);
    let xs = best_way(steps.iter().map(|s| &s[0]), share_x, (part.x, part.w));
    let ys = best_way(steps.iter().map(|s| &s[1]), share_y, (part.y, part.h));
    let path = xs
        .into_iter()
        .zip(ys)
        .enumerate()
        .map(|(i, (x, y))| {
            let middle = (i * each) as f64 + each as f64 / 2.0;
            (shot.from + middle / video.fps, Point::new(x, y))
        })
        .collect();
    Ok(Subject {
        seen: Seen::Action,
        path,
    })
}

/// What stands out by its colour from the rest of a picture, given as from
/// [`Video::read_colours`]: orange balloons on a grey sea do, the sea does not, however much it
/// moves. Only `part` of the picture counts. A profile adds up to 1, or to 0 when nothing stands out.
fn colours(cells: &[u8], part: Rect) -> Profile {
    let (light, colour) = cells.split_at(BINS * BINS);
    let (blue, red) = colour.split_at(BINS * BINS);
    let cells: Vec<[f32; 3]> = (0..BINS * BINS)
        // Brightness counts little: a white sky is nobody's subject.
        .map(|i| {
            [
                f32::from(light[i]) * 0.15,
                f32::from(blue[i]),
                f32::from(red[i]),
            ]
        })
        .collect();
    let inside = |i: usize| {
        let at = |k: usize| (k as f32 + 0.5) / BINS as f32;
        holds(part, at(i % BINS), at(i / BINS))
    };
    // How far each cell is from the others on average. Some of them stand for all.
    let seen = |(i, cell): (usize, &[f32; 3])| inside(i).then_some(*cell);
    let others: Vec<[f32; 3]> = (cells.iter().enumerate().filter_map(seen))
        .step_by(11)
        .collect();
    let mut out = [[0f32; BINS]; 2];
    if others.is_empty() {
        return out;
    }
    let rare: Vec<f32> = cells
        .iter()
        .map(|a| {
            let far = |b: &[f32; 3]| {
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
            };
            others.iter().map(far).sum::<f32>() / others.len() as f32
        })
        .collect();
    let mut sorted: Vec<f32> = (0..rare.len())
        .filter(|i| inside(*i))
        .map(|i| rare[i])
        .collect();
    sorted.sort_by(f32::total_cmp);
    let usual = sorted[sorted.len() * 6 / 10];
    if sorted[sorted.len() - 1] - usual < 3.0 {
        return out;
    }
    // A lamp at the edge has the strongest colour of all, and is not what the shot is about: what
    // is smaller than a twentieth of the picture counts no more than what comes next.
    let most = (sorted[sorted.len() * 95 / 100] - usual).max(3.0);
    let mut sum = 0.0;
    for (i, rare) in rare.iter().enumerate().filter(|(i, _)| inside(*i)) {
        let (x, y) = (i % BINS, i / BINS);
        let off =
            |k: usize, from: f32, len: f32| ((k as f32 + 0.5) / BINS as f32 - from) / len - 0.5;
        // Whoever framed it had the subject nearer the middle than the edge.
        let (dx, dy) = (off(x, part.x, part.w), off(y, part.y, part.h));
        let aimed = (-(dx.powi(2) + dy.powi(2)) / 0.22).exp();
        let much = (rare - usual).clamp(0.0, most).powi(2) * aimed;
        out[0][x] += much;
        out[1][y] += much;
        sum += much;
    }
    out.map(|side| side.map(|v| v / sum))
}

/// How much changes from `a` to `b` in each column and row of `part`, apart from the camera's move,
/// which is given in pixels of a picture `w` wide.
fn changes(moved: Move, a: &Plane, b: &Plane, w: usize, part: Rect) -> Profile {
    // Noise and what is left of the camera's move are not action.
    const NOISE: f32 = 10.0;
    let scale = a.w as f64 / w as f64;
    let (mx, my) = ((a.w - 1) as f64 / 2.0, (a.h - 1) as f64 / 2.0);
    let mut out = [[0f32; BINS]; 2];
    let each = 1.0 / (a.w * a.h) as f32;
    for y in 2..a.h - 2 {
        for x in 2..a.w - 2 {
            if !holds(part, x as f32 / a.w as f32, y as f32 / a.h as f32) {
                continue;
            }
            let (u, v) = moved.apply((x as f64 - mx) / scale, (y as f64 - my) / scale);
            let (u, v) = (u * scale + mx, v * scale + my);
            if u < 1.0 || v < 1.0 || u > (a.w - 2) as f64 || v > (a.h - 2) as f64 {
                continue;
            }
            let off = (b.at(u as f32, v as f32) - a.at(x as f32, y as f32)).abs() - NOISE;
            if off > 0.0 {
                out[0][x * BINS / a.w] += off * each;
                out[1][y * BINS / a.h] += off * each;
            }
        }
    }
    out
}

/// The middle of a window as large as `share` of the picture that keeps the most of what there is
/// to see in view over all steps, without running back and forth for it. It stays in the part of
/// the picture that begins at `from` and is `len` long.
fn best_way<'a>(
    steps: impl Iterator<Item = &'a [f32; BINS]>,
    share: f64,
    (from, len): (f32, f32),
) -> Vec<f32> {
    const PLACES: usize = 41;
    let half = share as f32 / 2.0;
    let center = from + len / 2.0;
    if half > 0.49 * len {
        return steps.map(|_| center).collect();
    }
    let place = |k: usize| from + half + (len - 2.0 * half) * k as f32 / (PLACES - 1) as f32;
    // Crossing the whole picture has to be worth about a second of all there is to see, and half
    // of it has to be seen better at the side than in the middle, where somebody aimed the camera.
    let effort = 1.0 / STEP as f32;
    const ASIDE: f32 = 0.5;
    let mut gained = [0f32; PLACES];
    let mut came_from: Vec<[usize; PLACES]> = Vec::new();
    for step in steps {
        let mut next = [0f32; PLACES];
        let mut from = [0usize; PLACES];
        for k in 0..PLACES {
            let middle = place(k);
            let view: f32 = step
                .iter()
                .enumerate()
                .map(|(i, change)| {
                    let off = ((i as f32 + 0.5) / BINS as f32 - middle).abs() / half;
                    // What is in the middle of the window counts most, and what is just out of it
                    // a little: something wider is shown from its middle, and not one side of it.
                    change
                        * match off {
                            ..1.0 => 1.0 - 0.5 * off * off,
                            _ => (0.75 - 0.25 * off).max(0.0),
                        }
                })
                .sum();
            let (best, before) = (0..PLACES)
                .map(|j| (gained[j] - effort * (place(j) - middle).abs(), j))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .expect("there are places");
            next[k] = best + view - ASIDE * (middle - center).abs();
            from[k] = before;
        }
        gained = next;
        came_from.push(from);
    }
    let mut k = (0..PLACES)
        .max_by(|&a, &b| gained[a].total_cmp(&gained[b]))
        .expect("there are places");
    let mut way: Vec<f32> = came_from
        .iter()
        .rev()
        .map(|from| {
            let here = place(k);
            k = from[k];
            here
        })
        .collect();
    way.reverse();
    way
}

/// The shape (width over height) a clip is shown in.
fn shape(p: &Project, shot: &Shot) -> f64 {
    let (w, h) = shot.room(p);
    f64::from(w) / f64::from(h)
}

/// The part of its picture a clip uses.
fn part(clip: &Clip) -> Rect {
    clip.crop.unwrap_or(Rect::FULL)
}

fn holds(part: Rect, x: f32, y: f32) -> bool {
    x >= part.x && x < part.x + part.w && y >= part.y && y < part.y + part.h
}

/// How much of a picture's width and height fills `shape`, as large as fits in `part` of it.
fn shares(asset: &Asset, part: Rect, shape: f64) -> (f64, f64) {
    let (w, h) = (f64::from(part.w), f64::from(part.h));
    let wide = f64::from(asset.width) * w / (f64::from(asset.height.max(1)) * h);
    ((shape / wide).min(1.0) * w, (wide / shape).min(1.0) * h)
}

/// How far the subject may be from the middle of the crop before the crop goes along, as a share
/// of the crop's size.
const LEASH: f64 = 0.12;
/// When it never gets further than this, the crop stays where it is.
const STAY: f64 = 0.2;

/// Aims a clip's crop at its subject, for example to fill a vertical video with wide footage. If
/// the subject stays in one place this only sets the clip's focus; if it moves, a new file is made
/// in which the crop follows it. Used again it lets go of what the last run did.
pub fn follow(job: &mut Job, project: &Project, item: &str) -> Result<Made> {
    let old = unwound(job, project, item, is_follow)?;
    let followed = old.is_some();
    let mut next = old.map_or_else(|| project.clone(), |(next, _)| next);
    let shot = Shot::of(&next, job.dir, item)?;
    shot.plays()?;
    ensure!(shot.shows(), "A sound has no picture.");
    shot.no_cut_out(&next)?;
    let done = |said: String, next: &Project| -> Result<Made> {
        Ok(Made {
            said,
            items: vec![item.into()],
            moved: TimeMap::default(),
            project: made::checked(project, next)?,
        })
    };
    let (w, h) = (f64::from(shot.asset.width), f64::from(shot.asset.height));
    let shape = shape(&next, &shot);
    let part = part(&shot.clip);
    let (share_x, share_y) = shares(&shot.asset, part, shape);
    // Of the part of the picture the clip uses.
    let (fills_x, fills_y) = (share_x / f64::from(part.w), share_y / f64::from(part.h));
    if fills_x.min(fills_y) >= 0.98 {
        let fits = "The whole picture fits this shape";
        if followed {
            return done(fits.into(), &next);
        }
        bail!(NothingToDo(format!("{fits} already.")));
    }
    let sideways = fills_x < fills_y;
    let (share, room) = if sideways {
        (share_x, (part.x, part.x + part.w))
    } else {
        (share_y, (part.y, part.y + part.h))
    };
    let room = (
        f64::from(room.0) + share / 2.0,
        f64::from(room.1) - share / 2.0,
    );
    let subject = job.part((0.0, 0.3), |job| look(job, &next, &shot, shape))?;
    let along = |p: &Point| f64::from(if sideways { p.x } else { p.y });
    let inside = |v: f64| v.clamp(room.0, room.1);
    let places: Vec<(f64, f64)> = subject
        .path
        .iter()
        .map(|(t, p)| (*t, inside(along(p))))
        .collect();
    let least = places.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let most = places.iter().map(|p| p.1).fold(0.0, f64::max);
    let what = match subject.seen {
        Seen::Face => "the face",
        Seen::Action => "the action",
        Seen::Nothing => bail!(NothingToDo(
            "Nobody and nothing moves here, so there is nothing to follow.".into()
        )),
    };
    if (most - least) / 2.0 <= STAY * share {
        let mut points: Vec<f32> = subject
            .path
            .iter()
            .map(|(_, p)| if sideways { p.y } else { p.x })
            .collect();
        points.sort_by(f32::total_cmp);
        let across = points[points.len() / 2];
        let along = ((least + most) / 2.0) as f32;
        let clip = shot.clip_in(&mut next)?;
        clip.fit = Fit::Cover;
        clip.focus = Some(if sideways {
            Point::new(along, across)
        } else {
            Point::new(across, along)
        });
        return done(format!("The picture is centred on {what}"), &next);
    }

    let wide = shot.wider(&next);
    let lead = shot.from - wide.from;
    let video = Video::open(&wide.file, next.canvas.fps)?;
    let count = video.count(wide.to - wide.from);
    let way = glide(&places, (wide.from, video.fps, count), share, room);
    let across = Point::new(part.x + part.w / 2.0, part.y + part.h / 2.0);
    let path: Vec<(f64, Point)> = way
        .iter()
        .enumerate()
        .step_by(((video.fps / 10.0).round() as usize).max(1))
        .map(|(i, &v)| {
            let v = (v * 1e5).round() as f32 / 1e5;
            let at = if sideways {
                Point::new(v, across.y)
            } else {
                Point::new(across.x, v)
            };
            (i as f64 / video.fps, at)
        })
        .collect();
    let even = |side: f64, most: usize| (((side / 2.0).round() as usize) * 2).clamp(2, most);
    let size = (
        even(share_x * w, video.width),
        even(share_y * h, video.height),
    );
    let tool = Tool::Follow {
        shape,
        way: path.clone(),
        focus: shot.clip.focus,
        crop: shot.clip.crop,
    };
    let role = shot.asset.role;
    let asset = made::make(job, &mut next, &wide, tool, role, |job, out, tool| {
        job.part((0.3, 1.0), |job| {
            redraw(job, &wide, &video, out, size, |i| {
                let at = |across: f32| f64::from(across) - 0.5;
                View {
                    x: w * if sideways { way[i] - 0.5 } else { at(across.x) },
                    y: h * if sideways { at(across.y) } else { way[i] - 0.5 },
                    turn: 0.0,
                    scale: 1.0,
                }
            })
        })?;
        Ok(tool)
    })?;
    let crop = (share_x as f32, share_y as f32);
    let time = |t| t - wide.from;
    made::keep_known(job, &mut next, &wide, &asset, true, time, |face| {
        let (cx, cy) = (face.x + face.w / 2.0, face.y + face.h / 2.0);
        let middle = into(&path, crop, time(face.t), Point::new(cx, cy));
        let (w, h) = (face.w / crop.0, face.h / crop.1);
        FaceSample {
            x: middle.x - w / 2.0,
            y: middle.y - h / 2.0,
            w,
            h,
            ..face
        }
    })?;
    let length = shot.item.duration;
    let clip = shot.clip_in(&mut next)?;
    clip.asset = asset;
    clip.src_in = lead;
    clip.fit = Fit::Cover;
    clip.focus = None;
    clip.crop = None;
    aim(clip, length, |t, p| into(&path, crop, lead + t, p));
    done(format!("The picture follows {what}"), &next)
}

/// Frozen pictures between or beside the clips `beside` framed as those are, so that nothing jumps
/// where the picture stands still.
pub(crate) fn stills(project: &Project, dir: &Path, beside: &[String]) -> Vec<Op> {
    let items = &project.main().items;
    let framed = |item: &Item, still: &MadeFrom| -> Option<(Fit, Option<Point>, Option<Rect>)> {
        let clip = item.clip().filter(|_| beside.contains(&item.id))?;
        if clip.asset == still.asset {
            return Some((clip.fit, clip.focus, clip.crop));
        }
        let made = made_from(project, dir, &clip.asset).filter(|m| m.asset == still.asset)?;
        match &made.tool {
            Tool::Follow { way, crop, .. } => {
                let at = middle(way, still.from - made.from);
                Some((Fit::Cover, Some(at), *crop))
            }
            // Stabilized, backwards or ramped, it is the same whole picture.
            _ => Some((clip.fit, clip.focus, clip.crop)),
        }
    };
    let mut ops = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let Some(asset) = item.clip().and_then(|clip| project.asset(&clip.asset)) else {
            continue;
        };
        let still = made_from(project, dir, &asset.id);
        let Some(still) = still.filter(|m| matches!(m.tool, Tool::Freeze { .. })) else {
            continue;
        };
        // It has the whole frame unless that is very large.
        let shape = |asset: &Asset| f64::from(asset.width) / f64::from(asset.height.max(1));
        let whole = (project.asset(&still.asset))
            .is_some_and(|source| (shape(source) / shape(asset) - 1.0).abs() < 0.01);
        let near = [i.checked_sub(1), Some(i + 1)].into_iter().flatten();
        let mut near = near.filter_map(|k| framed(items.get(k)?, &still));
        if let Some((fit, focus, crop)) = near.next().filter(|_| whole) {
            ops.push(Op::Patch {
                item: item.id.clone(),
                patch: json!({ "fit": fit, "focus": focus, "crop": crop }),
            });
        }
    }
    ops
}

/// The middle of the crop at each of `count` frames from source second `from` on, within `room`: it
/// goes along only when the subject reaches the end of its leash, and starts and stops gently.
fn glide(
    places: &[(f64, f64)],
    (from, fps, count): (f64, f64, usize),
    share: f64,
    room: (f64, f64),
) -> Vec<f64> {
    let leash = LEASH * share;
    let mut here = places[0].1;
    let mut way: Vec<Move> = (0..count)
        .map(|i| {
            let there = between(places, from + i as f64 / fps);
            here = here.clamp(there - leash, there + leash);
            Move {
                x: here,
                ..Move::default()
            }
        })
        .collect();
    way = super::shake::smooth(&way, fps * 0.5);
    way.iter().map(|m| m.x.clamp(room.0, room.1)).collect()
}

/// The value at `t` on straight lines between points in order of time.
fn between(points: &[(f64, f64)], t: f64) -> f64 {
    let i = points.partition_point(|p| p.0 <= t);
    match (i.checked_sub(1).map(|i| points[i]), points.get(i)) {
        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0),
        (Some(a), None) => a.1,
        (None, Some(b)) => b.1,
        (None, None) => 0.5,
    }
}

/// The middle of the crop at second `t` of the made file.
fn middle(path: &[(f64, Point)], t: f64) -> Point {
    let on = |of: fn(&Point) -> f32| {
        let line: Vec<(f64, f64)> = path.iter().map(|(t, p)| (*t, f64::from(of(p)))).collect();
        between(&line, t) as f32
    };
    Point::new(on(|p| p.x), on(|p| p.y))
}

/// Where a point of the whole picture is in the cropped one.
fn into(path: &[(f64, Point)], (w, h): (f32, f32), t: f64, p: Point) -> Point {
    let at = middle(path, t);
    Point::new((p.x - at.x) / w + 0.5, (p.y - at.y) / h + 0.5)
}

/// Points the zooms and the camera move of a clip somewhere else. `to` gets seconds of the clip's
/// file from where the clip starts, and a point.
fn aim(clip: &mut Clip, length: f64, to: impl Fn(f64, Point) -> Point) {
    let speed = clip.speed;
    let inside = |p: Point| Point::new(p.x.clamp(0.0, 1.0), p.y.clamp(0.0, 1.0));
    for zoom in &mut clip.zooms {
        let t = (zoom.at + zoom.duration / 2.0) * speed;
        zoom.focus = zoom.focus.map(|p| inside(to(t, p)));
    }
    if let Some(camera) = &mut clip.ken_burns {
        camera.from_focus = camera.from_focus.map(|p| inside(to(0.0, p)));
        camera.to_focus = camera.to_focus.map(|p| inside(to(length * speed, p)));
    }
}

fn is_follow(tool: &Tool) -> bool {
    matches!(tool, Tool::Follow { .. })
}

/// Gives the clips their whole picture back that follow somebody into another shape than they are
/// shown in, as after the canvas got a new shape. Returns the ids of those clips too.
pub fn let_go(ws: &Workspace, dir: &Path, project: &Project) -> Result<(Project, Vec<String>)> {
    let job = Job {
        ws,
        dir,
        stop: &Stop::default(),
        progress: &mut |_| {},
    };
    let (mut next, mut gone) = (project.clone(), Vec::new());
    for item in project.tracks.iter().flat_map(|track| &track.items) {
        let made = |item: &Item| made_from(project, dir, &item.clip()?.asset);
        let Some(Tool::Follow { shape: into, .. }) = made(item).map(|made| made.tool) else {
            continue;
        };
        let Ok(shot) = Shot::of(project, dir, &item.id) else {
            continue;
        };
        if (shape(project, &shot) / into - 1.0).abs() < 0.02 {
            continue;
        }
        // A cut-out that was made of the narrow picture keeps the clip as it is.
        if let Ok(Some((whole, _))) = unwound(&job, &next, &item.id, is_follow) {
            next = whole;
            gone.push(item.id.clone());
        }
    }
    Ok((next, gone))
}

/// Gives a clip its whole picture back.
pub(super) fn unfollow(
    p: &mut Project,
    shot: &Shot,
    made: &MadeFrom,
    asset: &str,
) -> Result<TimeMap> {
    let Tool::Follow {
        shape,
        way,
        focus,
        crop,
    } = &made.tool
    else {
        bail!("this clip follows nothing");
    };
    let recording = p.asset(asset).context("the recording is gone")?;
    let (w, h) = shares(recording, crop.unwrap_or(Rect::FULL), *shape);
    let clip = shot.clip_in(p)?;
    clip.asset = asset.into();
    clip.src_in = made.from + shot.from;
    clip.focus = *focus;
    clip.crop = *crop;
    aim(clip, shot.item.duration, |t, p| {
        let at = middle(way, shot.from + t);
        Point::new((p.x - 0.5) * w as f32 + at.x, (p.y - 0.5) * h as f32 + at.y)
    });
    Ok(TimeMap::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a tall crop of a wide picture goes: cells with this colour in boxes of columns and
    /// rows, on a grey wall.
    fn aimed(things: &[((usize, usize), (usize, usize), [u8; 3])]) -> f32 {
        let mut cells = vec![128u8; BINS * BINS * 3];
        for &(columns, rows, colour) in things {
            for y in rows.0..rows.1 {
                for x in columns.0..columns.1 {
                    for (plane, value) in colour.into_iter().enumerate() {
                        cells[plane * BINS * BINS + y * BINS + x] = value;
                    }
                }
            }
        }
        let profile = colours(&cells, Rect::FULL);
        best_way([&profile[0]].into_iter(), 0.316, (0.0, 1.0))[0]
    }

    #[test]
    fn a_shot_is_aimed_at_what_it_is_about_and_not_at_the_brightest_lamp() {
        let machine = ((16, 32), (10, 38), [70, 118, 142]);
        let lamp = ((43, 46), (30, 42), [200, 210, 90]);
        let at = aimed(&[machine, lamp]);
        assert!((at - 0.5).abs() < 0.08, "{at}");
        // A ring wider than the crop is shown from its middle, and not one side of it.
        let ring = [
            ((12, 16), (8, 40), [220, 118, 138]),
            ((32, 36), (8, 40), [220, 118, 138]),
            ((16, 32), (8, 12), [220, 118, 138]),
            ((16, 32), (36, 40), [220, 118, 138]),
        ];
        let at = aimed(&ring);
        assert!((at - 0.5).abs() < 0.08, "{at}");
        // A person at the side is still what the picture is about.
        let person = ((33, 42), (14, 44), [90, 100, 190]);
        let at = aimed(&[person]);
        assert!((0.68..0.82).contains(&at), "{at}");
    }
}
