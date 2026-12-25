//! Everybody a recording shows, shot by shot, and how much their mouths move. Two people who share
//! one microphone sound alike; their mouths tell who speaks.

use std::io::Read;
use std::path::Path;
use std::process::{ChildStdout, Stdio};

use anyhow::{Context, Result, bail};

use super::face::{self, Face, LONG_SIDE, thinned};
use crate::generate::Stop;
use crate::media;
use crate::project::{AssetKind, FaceSample, Point, Rect};

/// Pictures a second. Lips open and close about five times a second.
const FPS: f64 = 10.0;
/// Every so many pictures the network looks for faces: each half second.
const EVERY: usize = 5;
/// Threads that look for faces, and the pictures that are read before they do.
const WORKERS: usize = 4;
const LOT: usize = WORKERS * 4 * EVERY;

/// What was seen between two camera cuts of the recording.
#[derive(Debug, Default)]
pub struct Shot {
    /// Source seconds. The cut may be up to a tenth of a second before `from`.
    pub from: f64,
    pub to: f64,
    pub people: Vec<Person>,
}

/// One face through a shot.
#[derive(Debug, Default)]
pub struct Person {
    /// About every half second.
    pub faces: Vec<FaceSample>,
    /// Source seconds and how much the mouth moved since the picture before, apart from the head.
    pub mouth: Vec<(f64, f32)>,
}

impl Person {
    /// Where the face mostly is.
    pub fn place(&self) -> Rect {
        let middle = |of: fn(&FaceSample) -> f32| {
            let mut all: Vec<f32> = self.faces.iter().map(of).collect();
            all.sort_by(f32::total_cmp);
            all.get(all.len() / 2).copied().unwrap_or(0.0)
        };
        Rect {
            x: middle(|f| f.x),
            y: middle(|f| f.y),
            w: middle(|f| f.w),
            h: middle(|f| f.h),
        }
    }
}

/// Whether two faces of about one size are in about one place, as those of one person are who
/// sits still.
pub fn same_place(a: Rect, b: Rect) -> bool {
    let near = |a: f32, a_long: f32, b: f32, b_long: f32| {
        (a + a_long / 2.0 - b - b_long / 2.0).abs() < 0.3 * (a_long + b_long)
    };
    near(a.x, a.w, b.x, b.w) && near(a.y, a.h, b.y, b.h) && (0.6..1.7).contains(&(a.h / b.h))
}

impl Shot {
    /// The people the shot is about: there for a good part of it, and not far smaller than the
    /// largest, as somebody in the background is.
    pub fn shown(&self) -> Vec<&Person> {
        let looks = ((self.to - self.from) * FPS / EVERY as f64).max(1.0);
        let there = |p: &&Person| p.faces.len() as f64 >= 0.4 * looks;
        let people: Vec<&Person> = self.people.iter().filter(there).collect();
        let tallest = people.iter().map(|p| p.place().h).fold(0.0, f32::max);
        let large = |p: &&Person| p.place().h >= 0.45 * tallest;
        people.into_iter().filter(large).collect()
    }
}

/// A recording, looked at from one end to the other.
#[derive(Debug, Default)]
pub struct Watched {
    pub shots: Vec<Shot>,
}

impl Watched {
    /// When the recording changes its own camera, up to a tenth of a second late.
    pub fn cuts(&self) -> Vec<f64> {
        self.shots.iter().skip(1).map(|shot| shot.from).collect()
    }

    /// The largest face at each moment.
    pub fn largest(&self) -> Vec<FaceSample> {
        let people = self.shots.iter().flat_map(|shot| &shot.people);
        let mut all: Vec<FaceSample> = people.flat_map(|p| &p.faces).copied().collect();
        let size = |f: &FaceSample| f.w * f.h;
        all.sort_by(|a, b| a.t.total_cmp(&b.t).then(size(b).total_cmp(&size(a))));
        all.dedup_by_key(|face| face.t);
        thinned(all)
    }
}

/// Looks through `range` (source seconds) of the video at `path`.
pub fn watch(path: &Path, range: (f64, f64), stop: &Stop) -> Result<Watched> {
    let info = media::probe(path)?;
    if info.kind != AssetKind::Video || info.width == 0 || info.height == 0 {
        return Ok(Watched::default());
    }
    let start = range.0.max(0.0);
    let end = range.1.min(info.duration);
    if end - start < 0.1 {
        return Ok(Watched::default());
    }
    let scale = (f64::from(LONG_SIDE) / f64::from(info.width.max(info.height))).min(1.0);
    let side = |v: u32| ((f64::from(v) * scale).round() as u32).max(2) & !1;
    let (width, height) = (side(info.width), side(info.height));

    let mut cmd = media::ffmpeg_command()?;
    let len = end - start;
    let frames = media::Frames::From {
        speed: 1.0,
        fps: FPS,
        len,
    };
    let filter = format!("scale={width}:{height}:flags=bicubic");
    media::picture_args(&mut cmd, path, start, frames, &filter);
    cmd.args(["-t", &format!("{len:.6}")])
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting ffmpeg to find faces in {}", path.display()))?;
    let mut pipe = child.stdout.take().context("ffmpeg gave no output pipe")?;

    let size = (width as usize, height as usize);
    let mut seen = Seen::new(size, start);
    let mut lot = next_lot(&mut pipe, size);
    let looked = (|| {
        while !lot.is_empty() {
            if stop.is_stopped() {
                bail!(crate::recipes::CANCELLED);
            }
            // ffmpeg decodes the next lot while the network looks at this one.
            let looks: Vec<&[u8]> = lot.iter().step_by(EVERY).map(Vec::as_slice).collect();
            let (faces, next) = std::thread::scope(|scope| {
                let parts = looks.chunks(looks.len().div_ceil(WORKERS));
                let workers: Vec<_> = parts
                    .map(|part| {
                        scope.spawn(move || -> Result<Vec<Vec<Face>>> {
                            let mut look = face::looker(width, height)?;
                            part.iter().map(|gray| look(gray)).collect()
                        })
                    })
                    .collect();
                let next = next_lot(&mut pipe, size);
                let faces: Result<Vec<_>> = workers
                    .into_iter()
                    .map(|worker| worker.join().expect("no worker panics"))
                    .collect();
                (faces, next)
            });
            seen.take(std::mem::replace(&mut lot, next), faces?.concat());
        }
        Ok(())
    })();
    drop(pipe);
    let _ = child.kill();
    let _ = child.wait();
    looked?;
    if seen.window.is_empty() {
        bail!("ffmpeg returned no frames from {}", path.display());
    }
    Ok(seen.finish(end))
}

/// The next pictures, [`LOT`] of them unless the video ends.
fn next_lot(pipe: &mut ChildStdout, (w, h): (usize, usize)) -> Vec<Vec<u8>> {
    let mut lot = Vec::with_capacity(LOT);
    while lot.len() < LOT {
        let mut gray = vec![0u8; w * h];
        if pipe.read_exact(&mut gray).is_err() {
            break;
        }
        lot.push(gray);
    }
    lot
}

/// A face on its way through a shot.
struct Track {
    person: Person,
    /// The picture it was last seen in.
    at: usize,
    face: Face,
    parts: Parts,
}

/// What [`watch`] knows so far.
struct Seen {
    size: (usize, usize),
    start: f64,
    /// The picture the network looked at last and those after it, and the number of the first.
    window: Vec<Vec<u8>>,
    looked: usize,
    /// How much the picture changed last.
    change: f32,
    shots: Vec<Shot>,
    tracks: Vec<Track>,
}

impl Seen {
    fn new(size: (usize, usize), start: f64) -> Self {
        let first = Shot {
            from: start,
            ..Shot::default()
        };
        Seen {
            size,
            start,
            window: Vec::new(),
            looked: 0,
            change: 0.0,
            shots: vec![first],
            tracks: Vec::new(),
        }
    }

    fn time(&self, picture: usize) -> f64 {
        ((self.start + picture as f64 / FPS) * 100.0).round() / 100.0
    }

    /// Goes on with the pictures in `lot`; `faces` are those in each [`EVERY`]th of them.
    fn take(&mut self, lot: Vec<Vec<u8>>, faces: Vec<Vec<Face>>) {
        let mut faces = faces.into_iter();
        for (i, gray) in lot.into_iter().enumerate() {
            self.window.push(gray);
            if i % EVERY == 0 {
                self.step(faces.next().unwrap_or_default());
                let last = self.window.len() - 1;
                self.window.drain(..last);
                self.looked += last;
            }
        }
    }

    /// `found` are the faces in the last picture of the window.
    fn step(&mut self, found: Vec<Face>) {
        for k in 1..self.window.len() {
            let change = changed(&self.window[k - 1], &self.window[k], self.size.0);
            if change > 12.0 && change > 3.0 * self.change {
                self.cut(self.time(self.looked + k));
            }
            self.change = change;
        }
        let now = self.looked + self.window.len() - 1;
        let t = self.time(now);
        for face in found {
            let sample = face.sample(t);
            let parts = Parts::of(&self.window[now - self.looked], self.size, &face);
            let near = |track: &Track| {
                let away = f32::hypot(
                    track.face.nose.x - face.nose.x,
                    track.face.nose.y - face.nose.y,
                );
                let same = away < 0.5 * track.face.tall.max(face.tall)
                    && (0.6..1.7).contains(&(track.face.tall / face.tall));
                (same && track.at < now).then_some(away)
            };
            let known = (self.tracks.iter().enumerate())
                .filter_map(|(i, track)| Some((i, near(track)?)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let Some((i, _)) = known else {
                self.tracks.push(Track {
                    person: Person {
                        faces: vec![sample],
                        mouth: Vec::new(),
                    },
                    at: now,
                    face,
                    parts,
                });
                continue;
            };
            // Between two looks the face went straight from one place to the other.
            if self.tracks[i].at == self.looked {
                let (from, steps) = (self.tracks[i].face, self.window.len() - 1);
                for k in 1..=steps {
                    let there = from.towards(&face, k as f32 / steps as f32);
                    let next = Parts::of(&self.window[k], self.size, &there);
                    let moved = next.moved_since(&self.tracks[i].parts);
                    let t = self.time(self.looked + k);
                    self.tracks[i].person.mouth.push((t, moved));
                    self.tracks[i].parts = next;
                }
            }
            let track = &mut self.tracks[i];
            track.person.faces.push(sample);
            (track.at, track.face, track.parts) = (now, face, parts);
        }
    }

    /// The camera changes at `at`: the faces after it are other ones, or elsewhere.
    fn cut(&mut self, at: f64) {
        self.end(at);
        self.shots.push(Shot {
            from: at,
            ..Shot::default()
        });
    }

    fn end(&mut self, at: f64) {
        let shot = self.shots.last_mut().expect("there always is one");
        shot.to = at;
        let mut found: Vec<Person> = self.tracks.drain(..).map(|track| track.person).collect();
        found.sort_by_key(|person| std::cmp::Reverse(person.faces.len()));
        // Somebody who moved fast was taken for another person. Two people are there at once.
        for person in found {
            let place = person.place();
            let at_once = |other: &Person| {
                let there = |f: &&FaceSample| other.faces.iter().any(|o| o.t == f.t);
                person.faces.iter().filter(there).count() * 20 > person.faces.len()
            };
            let known = &mut shot.people;
            match known
                .iter_mut()
                .find(|other| same_place(place, other.place()) && !at_once(other))
            {
                Some(other) => {
                    other.faces.extend(person.faces);
                    other.faces.sort_by(|a, b| a.t.total_cmp(&b.t));
                    other.mouth.extend(person.mouth);
                    other.mouth.sort_by(|a, b| a.0.total_cmp(&b.0));
                }
                None => known.push(person),
            }
        }
    }

    fn finish(mut self, end: f64) -> Watched {
        self.end(end);
        Watched { shots: self.shots }
    }
}

/// How much two pictures differ on average, 0 to 255. Another camera's differs by 30 and more.
fn changed(a: &[u8], b: &[u8], width: usize) -> f32 {
    const APART: usize = 8;
    let rows = a.chunks(width).zip(b.chunks(width)).step_by(APART);
    let pixels = rows.flat_map(|(a, b)| a.iter().zip(b).step_by(APART));
    let (sum, n) = pixels.fold((0u32, 0u32), |(sum, n), (a, b)| {
        (sum + u32::from(a.abs_diff(*b)), n + 1)
    });
    sum as f32 / n.max(1) as f32
}

impl Face {
    /// This face on its way to `other`, `part` of the way.
    fn towards(&self, other: &Face, part: f32) -> Face {
        let go = |a: f32, b: f32| a + (b - a) * part;
        let point = |a: Point, b: Point| Point::new(go(a.x, b.x), go(a.y, b.y));
        Face {
            at: other.at,
            tall: go(self.tall, other.tall),
            nose: point(self.nose, other.nose),
            mouth: point(self.mouth, other.mouth),
        }
    }
}

/// Points across and down a part of a face, and how many more there are around it to look for the
/// same part again when the head moved a little.
const ACROSS: usize = 24;
const DOWN: usize = 16;
const ROOM: usize = 4;

/// The mouth of a face, and the part between the eyes and the nose, which only moves with the head.
struct Parts {
    mouth: Vec<f32>,
    nose: Vec<f32>,
}

impl Parts {
    fn of(gray: &[u8], size: (usize, usize), face: &Face) -> Self {
        let lips = Point::new(face.mouth.x, face.mouth.y + 0.04 * face.tall);
        Parts {
            mouth: part(gray, size, lips, face.tall),
            nose: part(gray, size, face.nose, face.tall),
        }
    }

    /// How much more the mouth changed than the head, in shares of the contrast of the face.
    fn moved_since(&self, before: &Parts) -> f32 {
        let (mouth, lips) = moved(&before.mouth, &self.mouth);
        let (nose, bridge) = moved(&before.nose, &self.nose);
        (mouth - 0.5 * nose) / lips.max(bridge).max(8.0)
    }
}

/// The picture around `middle`, where a face `tall` pixels high has its mouth or its nose.
fn part(gray: &[u8], (w, h): (usize, usize), middle: Point, tall: f32) -> Vec<f32> {
    let step = (0.42 * tall / ACROSS as f32, 0.28 * tall / DOWN as f32);
    let (columns, rows) = (ACROSS + 2 * ROOM, DOWN + 2 * ROOM);
    let mut points = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        let y = middle.y + (row as f32 - rows as f32 / 2.0) * step.1;
        let y = y.clamp(0.0, (h - 1) as f32);
        for column in 0..columns {
            let x = middle.x + (column as f32 - columns as f32 / 2.0) * step.0;
            let x = x.clamp(0.0, (w - 1) as f32);
            let (x0, y0) = (x as usize, y as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let at = |x: usize, y: usize| f32::from(gray[y * w + x]);
            let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
            let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
            points.push(top * (1.0 - fy) + bottom * fy);
        }
    }
    points
}

/// How much a part changed at the place where it changed least, and its contrast before.
fn moved(before: &[f32], now: &[f32]) -> (f32, f32) {
    let window = |points: &[f32], (dx, dy): (usize, usize)| -> ([f32; ACROSS * DOWN], f32) {
        let mut cut = [0.0; ACROSS * DOWN];
        for (row, line) in cut.chunks_mut(ACROSS).enumerate() {
            let from = (row + dy) * (ACROSS + 2 * ROOM) + dx;
            line.copy_from_slice(&points[from..from + ACROSS]);
        }
        let mean = cut.iter().sum::<f32>() / cut.len() as f32;
        (cut, mean)
    };
    let (old, mean) = window(before, (ROOM, ROOM));
    let contrast = (old.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / old.len() as f32).sqrt();
    let places = (0..=2 * ROOM).flat_map(|dy| (0..=2 * ROOM).map(move |dx| (dx, dy)));
    let least = places
        .map(|place| {
            let (new, level) = window(now, place);
            let shift = level - mean;
            let changes = new.iter().zip(&old).map(|(n, o)| (n - o - shift).abs());
            changes.sum::<f32>() / old.len() as f32
        })
        .fold(f32::MAX, f32::min);
    (least, contrast)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (usize, usize) = (320, 180);

    /// A face 80 pixels high: eyes and a nose that stay as they are, and lips `open` pixels apart.
    fn draw(gray: &mut [u8], (x, y): (usize, usize), open: usize) -> Face {
        let mut fill = |from: (usize, usize), size: (usize, usize), level: u8| {
            for row in from.1..from.1 + size.1 {
                gray[row * SIZE.0 + from.0..][..size.0].fill(level);
            }
        };
        fill((x, y), (60, 80), 170);
        fill((x + 12, y + 24), (10, 6), 60);
        fill((x + 38, y + 24), (10, 6), 60);
        fill((x + 27, y + 34), (6, 12), 130);
        fill((x + 18, y + 58), (24, 3), 90);
        fill((x + 20, y + 61), (20, open.max(1)), 30);
        Face {
            at: Rect {
                x: x as f32 / 320.0,
                y: y as f32 / 180.0,
                w: 60.0 / 320.0,
                h: 80.0 / 180.0,
            },
            tall: 80.0,
            nose: Point::new(x as f32 + 30.0, y as f32 + 36.0),
            mouth: Point::new(x as f32 + 30.0, y as f32 + 62.0),
        }
    }

    /// Two people: the left one talks, the right one nods. From picture 30 on another camera
    /// shows the right one elsewhere.
    fn watched(pictures: usize) -> Watched {
        let mut seen = Seen::new(SIZE, 0.0);
        let (mut lot, mut faces) = (Vec::new(), Vec::new());
        for i in 0..pictures {
            let mut gray = vec![if i < 30 { 100 } else { 220 }; SIZE.0 * SIZE.1];
            let nod = [0, 1, 2, 1][i % 4];
            let found = if i < 30 {
                let talks = draw(&mut gray, (30, 50), [1, 7, 3, 9, 2][i % 5]);
                let nods = draw(&mut gray, (220, 50 + nod), 1);
                vec![talks, nods]
            } else {
                vec![draw(&mut gray, (130, 60), 1)]
            };
            if i % EVERY == 0 {
                faces.push(found);
            }
            lot.push(gray);
        }
        seen.take(lot, faces);
        seen.finish(pictures as f64 / FPS)
    }

    #[test]
    fn a_mouth_that_talks_moves_and_one_that_nods_along_does_not() {
        let seen = watched(60);
        assert_eq!(seen.shots.len(), 2, "one for each camera");
        assert!((seen.shots[1].from - 3.0).abs() < 1e-6 && seen.shots[0].to == 3.0);
        let mut people = seen.shots[0].shown();
        people.sort_by(|a, b| a.place().x.total_cmp(&b.place().x));
        let mean = |p: &Person| p.mouth.iter().map(|m| m.1).sum::<f32>() / p.mouth.len() as f32;
        let (talks, nods) = (mean(people[0]), mean(people[1]));
        assert!(talks > 0.1 && talks > 3.0 * nods, "{talks} and {nods}");
        assert_eq!(seen.shots[1].shown().len(), 1);
    }

    #[test]
    fn somebody_who_moves_fast_stays_one_person() {
        let mut seen = Seen::new(SIZE, 0.0);
        let (mut lot, mut faces) = (Vec::new(), Vec::new());
        for look in 0..12 {
            // Leans over for a moment, further than a face goes in half a second, and comes back.
            let x = if (4..6).contains(&look) { 100 } else { 50 };
            for i in 0..EVERY {
                let mut gray = vec![100; SIZE.0 * SIZE.1];
                let face = draw(&mut gray, (x, 50), 1);
                if i == 0 {
                    faces.push(vec![face]);
                }
                lot.push(gray);
            }
        }
        seen.change = 255.0;
        seen.take(lot, faces);
        let shots = seen.finish(6.0).shots;
        let most = shots[0].people.iter().map(|p| p.faces.len()).max();
        assert_eq!(most, Some(10), "both times they sit there are one person");
    }
}
