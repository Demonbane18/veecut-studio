//! Which seconds of its footage a montage shows. Every file is looked over once, small and fast:
//! where a title card ends, what is black, where the camera changes and where something happens.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::documentary::past_opening;
use super::edges;
use crate::media::{self, MediaInfo};

/// Pictures a second that are compared.
const RATE: usize = 4;
/// Pictures a second in a long file, of which only keyframes are decoded.
const SPARSE: usize = 1;
const WIDTH: usize = 64;
const SIZE: usize = WIDTH * 36;
/// Decoding more pixels than this takes too long. It is three minutes of 1080p at 30 a second.
const PIXELS: f64 = 180.0 * 30.0 * 1920.0 * 1080.0;
/// The last frames of a file are often missing or black.
const LAST: f64 = 0.05;

/// One video file and what of it was shown.
pub(super) struct Moments {
    path: PathBuf,
    /// The first and the last second worth showing.
    pub from: f64,
    pub to: f64,
    rate: f64,
    /// How much of the picture is another one a step later, 0 to 1.
    changed: Vec<f32>,
    dark: Vec<bool>,
    used: Vec<(f64, f64)>,
}

impl Moments {
    /// Looks over a video. One that cannot be read counts as a video in which nothing happens.
    pub fn of(path: &Path, duration: f64) -> Moments {
        let info = media::probe(path).ok();
        let long = info.is_some_and(|info| cost(&info) > PIXELS);
        let rate = if long { SPARSE } else { RATE };
        let keyframes: &[&str] = if long { &["-skip_frame", "nokey"] } else { &[] };
        let pictures = pictures(path, rate, keyframes).unwrap_or_default();
        let changed = changed(&pictures);
        // Nobody wants the title card or the slate a video opens with, however long it stands.
        let card = match long {
            true => edges::past_card(path),
            false => edges::card_end(&changed, rate),
        };
        let looks = pictures.as_chunks().0;
        let dark: Vec<bool> = looks.iter().map(dark).collect();
        let plain: Vec<bool> = looks.iter().map(framed).collect();
        let end = closing(&changed, &dark, &plain, rate).unwrap_or(f64::INFINITY);
        let to = (duration - LAST).min(end).max(0.0);
        Moments {
            path: path.to_path_buf(),
            from: past_opening(duration).max(card).min(to),
            to,
            rate: rate as f64,
            changed,
            dark,
            used: Vec::new(),
        }
    }

    /// How many shots of `len` seconds it holds. A short clip gives up its opening for the first.
    pub fn holds(&self, len: f64) -> usize {
        let shots = ((self.to - self.from) / len + 1e-6).floor() as usize;
        shots.max(usize::from(self.to >= len))
    }

    /// Says that these seconds are on screen already.
    pub fn shown(&mut self, from: f64, to: f64) {
        self.used.push((from, to));
    }

    /// The liveliest `len` seconds between `from` and `to` that nobody saw yet and that have no
    /// black frame, or None. They count as shown then.
    pub fn take(&mut self, from: f64, to: f64, len: f64) -> Option<f64> {
        /// Black shots looked at before the rest of the stretch is given up.
        const TRIES: usize = 8;
        let last = to.min(self.to) - len;
        let steps = ((last - from) * self.rate).floor().max(0.0) as usize;
        let starts = (0..=steps).map(|step| from + step as f64 / self.rate);
        let free = |at: f64| {
            let apart = |&(a, b): &(f64, f64)| at + len <= a + 1e-6 || at >= b - 1e-6;
            at <= last + 1e-6 && self.used.iter().all(apart)
        };
        let mut starts: Vec<(f64, f32)> = starts
            .filter(|at| free(*at))
            .map(|at| (at, self.worth(at, len)))
            .collect();
        starts.sort_by(|a, b| b.1.total_cmp(&a.1));
        for _ in 0..TRIES {
            let &(at, _) = starts.first()?;
            match black(&self.path, at, len) {
                None => {
                    self.shown(at, at + len);
                    return Some(at);
                }
                Some(end) => starts.retain(|(other, _)| *other >= end || other + len < at),
            }
        }
        None
    }

    /// How much there is to see in a shot. Black and another shot in the middle of it count
    /// against it.
    fn worth(&self, at: f64, len: f64) -> f32 {
        /// More than this changes only when the camera does.
        const CUT: f32 = 0.6;
        let first = (at * self.rate).floor() as usize;
        let last = ((at + len) * self.rate).ceil() as usize;
        let part = |all: usize| first.min(all)..last.min(all);
        if self.dark[part(self.dark.len())].contains(&true) {
            return -1.0;
        }
        let steps = &self.changed[part(self.changed.len())];
        let lively = steps.iter().filter(|share| **share <= CUT).sum::<f32>();
        let cuts = steps.iter().filter(|share| **share > CUT).count();
        lively / steps.len().max(1) as f32 - cuts as f32 * CUT
    }
}

fn cost(info: &MediaInfo) -> f64 {
    info.duration * info.fps * f64::from(info.width) * f64::from(info.height)
}

/// The last black frame in or right beside a shot, in seconds of the file. The frames beside it
/// count too: rounding can show them.
fn black(path: &Path, at: f64, len: f64) -> Option<f64> {
    const BESIDE: f64 = 0.04;
    let end = edges::black_until(path, (at - BESIDE).max(0.0), at + len + BESIDE)?;
    Some(end.max(at) + BESIDE)
}

/// `rate` small grey pictures a second of a file. `part` says how ffmpeg reads it.
pub(super) fn pictures(path: &Path, rate: usize, part: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = media::ffmpeg_command()?;
    cmd.args(part)
        .arg("-i")
        .arg(path)
        .args(["-map", &format!("0:{}", media::PICTURE)])
        .arg("-vf")
        .arg(format!(
            "fps={rate}:start_time=0,scale=64:36:flags=area,format=gray"
        ))
        .args(["-f", "rawvideo", "-"]);
    media::run(&mut cmd)
}

/// The share of each of these pictures that is not what it was in the one before.
pub(super) fn changed(pictures: &[u8]) -> Vec<f32> {
    let share = |pair: &[[u8; SIZE]]| {
        let moved = pair[0].iter().zip(&pair[1]);
        moved.filter(|(a, b)| a.abs_diff(**b) > 6).count() as f32 / SIZE as f32
    };
    pictures.as_chunks().0.windows(2).map(share).collect()
}

/// Hardly anything is to be seen of such a picture on a phone.
fn dark(picture: &[u8; SIZE]) -> bool {
    picture.iter().filter(|light| **light < 26).count() * 10 >= SIZE * 9
}

/// Whether all around the edge the picture is one plain color, as on a card with a logo.
fn framed(picture: &[u8; SIZE]) -> bool {
    let edge = |i: &usize| {
        let (x, y) = (i % WIDTH, i / WIDTH);
        x == 0 || y == 0 || x == WIDTH - 1 || y == SIZE / WIDTH - 1
    };
    let mut around: Vec<u8> = (0..SIZE).filter(edge).map(|i| picture[i]).collect();
    around.sort_unstable();
    let middle = around[around.len() / 2];
    let same = around.iter().filter(|light| light.abs_diff(middle) <= 8);
    same.count() * 20 >= around.len() * 19
}

/// When the logo or the card begins that a video closes with: pictures with a plain edge up to the
/// end, after a cut or a dip to black. `rate` is how many pictures a second these are.
fn closing(changed: &[f32], dark: &[bool], framed: &[bool], rate: usize) -> Option<f64> {
    let last = |i: &usize| dark[*i] || framed[*i];
    let run = (0..dark.len()).rev().take_while(last).count();
    let run = run.min(edges::CARD as usize * rate);
    let start = dark.len() - run;
    let cut = |i: &usize, least: f32| *i > 0 && changed[i - 1] > least;
    (start..dark.len())
        .find(|i| dark[*i] || cut(i, 0.6))
        .or_else(|| (start..dark.len()).rfind(|i| cut(i, 0.3)))
        .map(|i| i as f64 / rate as f64)
}

/// Which of `room.len()` files comes next, `shots` times, when file `i` has room for `room[i]`
/// shots. All of them come in turn, each round in another order, so that nobody thinks the video
/// begins again. Shorter than asked when there is no room left.
pub(super) fn turns(room: &[usize], shots: usize) -> Vec<usize> {
    let n = room.len();
    let common = |mut a: usize, mut b: usize| {
        while b > 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    // Every step that meets all files once before it comes back to the first.
    let mut steps: Vec<usize> = (1..n.max(2)).filter(|step| common(*step, n) == 1).collect();
    steps.sort_by_key(|step| (*step != 1, step.abs_diff(n / 2)));
    let mut left = room.to_vec();
    let mut out = Vec::new();
    let mut at = n.saturating_sub(1);
    for round in 0.. {
        if out.len() >= shots || left.iter().all(|room| *room == 0) {
            break;
        }
        for _ in 0..n {
            at = (at + steps[round % steps.len()]) % n;
            if left[at] > 0 && out.len() < shots {
                left[at] -= 1;
                out.push(at);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box that comes after a second and moves for two more, and a black second.
    fn launch(dir: &Path) -> PathBuf {
        let file = dir.join("launch.mp4");
        let mut cmd = media::ffmpeg_command().unwrap();
        cmd.args(["-f", "lavfi", "-i", "color=c=gray:s=160x90:r=30:d=20"]);
        cmd.args(["-f", "lavfi", "-i", "color=c=white:s=60x60:r=30:d=20"]);
        cmd.arg("-filter_complex").arg(
            "[0][1]overlay=x='if(between(t,12,14),(t-12)*50,if(gt(t,14),100,0))':y=10:enable='gt(t,1)',\
             drawbox=c=black:t=fill:enable='between(t,6,7)'",
        );
        media::run(cmd.args(["-pix_fmt", "yuv420p"]).arg(&file)).unwrap();
        file
    }

    #[test]
    fn a_shot_shows_what_happens_and_nothing_twice() {
        if media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut film = Moments::of(&launch(dir.path()), 20.0);
        assert_eq!(film.from, 5.0, "past the opening");
        let best = film.take(5.0, 20.0, 2.0).unwrap();
        assert!((11.5..=12.5).contains(&best), "{best}");
        let mut shown = vec![best];
        while let Some(at) = film.take(5.0, 20.0, 2.0) {
            assert!(shown.iter().all(|other| (other - at).abs() > 1.99), "{at}");
            assert!(at > 7.0 || at + 2.0 < 6.0, "{at} is black");
            shown.push(at);
        }
        assert!(shown.len() >= 4, "{shown:?}");
    }

    #[test]
    fn the_logo_at_the_end_is_no_shot() {
        let (no, yes) = (false, true);
        let still = [0.0; 7];
        let film = [no; 8];
        assert_eq!(closing(&still, &film, &film, 1), None);
        // A product before a white wall, up to the end.
        assert_eq!(closing(&still, &film, &[yes; 8], 1), None);
        let card = [no, no, no, no, no, yes, yes, yes];
        let cut = [0.1, 0.1, 0.1, 0.1, 0.9, 0.0, 0.0];
        assert_eq!(closing(&cut, &film, &card, 1), Some(5.0));
        let dip = [no, no, no, no, yes, no, no, no];
        assert_eq!(closing(&still, &dip, &card, 1), Some(4.0));
    }

    #[test]
    fn every_file_gets_its_turn_in_another_order_each_round() {
        let order = turns(&[3, 3, 3, 3, 3], 15);
        for round in order.chunks(5) {
            let mut files = round.to_vec();
            files.sort_unstable();
            assert_eq!(files, [0, 1, 2, 3, 4], "{order:?}");
        }
        assert_eq!(order[..5], [0, 1, 2, 3, 4]);
        assert_ne!(order[5..10], order[..5]);
        assert!(order.windows(2).all(|pair| pair[0] != pair[1]), "{order:?}");
        assert_eq!(turns(&[1, 4, 0], 10), [0, 1, 1, 1, 1], "all there is");
        assert_eq!(turns(&[2], 3), [0, 0]);
        assert!(turns(&[], 3).is_empty());
    }
}
