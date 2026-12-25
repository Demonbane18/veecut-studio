//! The edges of what a first cut keeps, looked at and not only listened to. The breath kept beside
//! the words can reach into a title card or another shot. A few frames of that flash at the cut,
//! or make the first picture of the video, which is its cover, black.
use super::*;

/// A card needs a pause at least this long.
const PAUSE: f64 = 1.0;
/// A breath is shorter than this, so nothing further from the words is looked at.
const BREATH: f64 = 0.6;
/// A word can begin and end this much earlier or later than the transcript says.
const LOOSE: f64 = 0.15;
/// This much of the end of a word nobody misses, and a flash everybody sees.
const TAIL: f64 = 0.06;

/// The breath at one end of a kept stretch.
struct Breath {
    stretch: usize,
    before: bool,
    /// Where the words are, which stay whole.
    word: f64,
    edge: f64,
}

/// Takes the pictures that do not belong to the words off the ends of `keep`, stretches of the
/// recording `source` in order. The words of `t` stay whole.
pub(super) fn settle(source: &Path, t: &Transcript, keep: &mut [(f64, f64)]) {
    let mut breaths = Vec::new();
    for (stretch, &(from, to)) in keep.iter().enumerate() {
        let first = t.words.iter().find(|word| word.end > from);
        let last = t.words.iter().rfind(|word| word.start < to);
        let (Some(first), Some(last)) = (first, last) else {
            continue;
        };
        let since = stretch.checked_sub(1).map(|before| from - keep[before].1);
        let until = keep.get(stretch + 1).map(|next| next.0 - to);
        let mut look = |before, pause: Option<f64>, word: f64, edge: f64| {
            let word = word.clamp(from, to);
            if pause.is_none_or(|pause| pause >= PAUSE) && word != edge {
                breaths.push(Breath {
                    stretch,
                    before,
                    word,
                    edge,
                });
            }
        };
        look(true, since, first.start, from);
        look(false, until, last.end, to);
    }
    // Every look starts ffmpeg. Four at a time are enough for the hundred of a long talk.
    let edges: Vec<_> = std::thread::scope(|scope| {
        let look = |lot: &[Breath]| -> Vec<_> {
            let edge = |b: &Breath| Some((b.stretch, b.before, b.settled(source)?));
            lot.iter().filter_map(edge).collect()
        };
        let lots = breaths.chunks(breaths.len().div_ceil(4).max(1));
        let lots: Vec<_> = lots.map(|lot| scope.spawn(move || look(lot))).collect();
        let done = lots.into_iter().map(|lot| lot.join().unwrap_or_default());
        done.flatten().collect()
    });
    for (stretch, before, edge) in edges {
        match before {
            true => keep[stretch].0 = edge,
            false => keep[stretch].1 = edge,
        }
    }
}

/// Takes the last frames of another shot off the ends of `keep` where the recording changes its own
/// camera right beside a cut, unless a word is in them. `shots` is when it does, to a tenth of a
/// second.
pub(super) fn off_shots(source: &Path, t: &Transcript, shots: &[f64], keep: &mut [(f64, f64)]) {
    /// A shot this short is only a flash.
    const FLASH: f64 = 0.4;
    let mut near = Vec::new();
    for (stretch, &(from, to)) in keep.iter().enumerate() {
        let within = |a: f64, b: f64| shots.iter().filter(move |at| (a..=b).contains(*at));
        near.extend(within(from, from + FLASH + 0.1).map(|&at| (stretch, true, at)));
        near.extend(within(to - FLASH, to + 0.1).map(|&at| (stretch, false, at)));
    }
    let about: Vec<f64> = near.iter().map(|near| near.2).collect();
    for ((stretch, before, _), at) in near.into_iter().zip(exact(source, &about)) {
        let (from, to) = keep[stretch];
        let first = t.words.iter().find(|word| word.end > from);
        let last = t.words.iter().rfind(|word| word.start < to);
        if before && at > from && at < from + FLASH && first.is_some_and(|w| at <= w.start + 0.05) {
            keep[stretch].0 = at;
        }
        if !before && at < to && at > to - FLASH && last.is_some_and(|w| at >= w.end - 0.05) {
            keep[stretch].1 = at - 0.001;
        }
    }
}

/// The recording's own camera changes in `about`, each known to a tenth of a second, to the frame.
pub(super) fn exact(source: &Path, about: &[f64]) -> Vec<f64> {
    /// The frame at the change belongs to what comes after it, whatever the rounding.
    const HAIR: f64 = 0.0005;
    let find = |t: f64| {
        let middle = t - 0.05;
        let near = changes(source, (t - 0.25).max(0.0), t + 0.15).unwrap_or_default();
        let near = near.into_iter().map(|at| at + HAIR);
        near.min_by(|a, b| (a - middle).abs().total_cmp(&(b - middle).abs()))
            .unwrap_or(middle.max(0.0))
    };
    std::thread::scope(|scope| {
        let lots = about.chunks(about.len().div_ceil(4).max(1));
        let look = |lot: &[f64]| -> Vec<f64> { lot.iter().map(|&t| find(t)).collect() };
        let lots: Vec<_> = lots.map(|lot| scope.spawn(move || look(lot))).collect();
        let done = lots
            .into_iter()
            .zip(about.chunks(about.len().div_ceil(4).max(1)));
        done.flat_map(|(lot, about)| lot.join().unwrap_or_else(|_| about.to_vec()))
            .collect()
    })
}

impl Breath {
    /// Where the shot with the words in it begins or ends, if that is inside the breath.
    fn settled(&self, source: &Path) -> Option<f64> {
        /// Clear of the frame before, whatever the rounding.
        const HAIR: f64 = 0.004;
        let (from, to) = if self.before {
            (self.edge.max(self.word - BREATH), self.word + LOOSE)
        } else {
            (
                (self.word - LOOSE).max(0.0),
                self.edge.min(self.word + BREATH),
            )
        };
        let changes = changes(source, from, to).unwrap_or_default();
        if self.before {
            let begins = changes.into_iter().reduce(f64::max)?;
            Some((begins + HAIR).min(self.word))
        } else {
            let ends = changes.into_iter().reduce(f64::min)?;
            Some(match ends >= self.word - TAIL {
                true => ends - HAIR,
                false => self.word,
            })
        }
    }
}

/// When the picture changes hard, or into or out of black, between `from` and `to`. Black is a
/// picture nearly all of which is dark, so that a card with a name on it counts.
fn changes(source: &Path, from: f64, to: f64) -> Result<Vec<f64>> {
    let mut cmd = std::process::Command::new(media::ffmpeg()?);
    cmd.args(["-hide_banner", "-nostdin"])
        .args(["-ss", &format!("{from:.3}")])
        .args(["-t", &format!("{:.3}", to - from), "-i"])
        .arg(source)
        .args(["-map", &format!("0:{}", media::PICTURE)])
        .args([
            "-vf",
            "scdet=t=12,blackdetect=d=0.001:pic_th=0.9:pix_th=0.1",
        ])
        .args(["-f", "null", "-"]);
    let out = cmd.output().context("looking at the edge of a cut")?;
    let said = String::from_utf8_lossy(&out.stderr);
    let after = |line: &str, name: &str| -> Option<f64> {
        let value = line.split(name).nth(1)?.trim_start();
        let end = value.find(|c: char| !c.is_ascii_digit() && c != '.');
        value[..end.unwrap_or(value.len())].parse().ok()
    };
    // At both ends of what was looked at nothing changes: the looking begins and stops there.
    let inside = |at: &f64| *at > 0.02 && *at < to - from - 0.05;
    let times = said.lines().flat_map(|line| {
        ["lavfi.scd.time:", "black_start:", "black_end:"].map(|name| after(line, name))
    });
    let times = times.flatten().filter(inside);
    Ok(times.map(|at| from + at).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::TranscriptWord;

    fn said(words: &[(f64, f64)]) -> Transcript {
        let words = words.iter().map(|&(start, end)| TranscriptWord {
            text: "word".into(),
            start,
            end,
            confidence: None,
        });
        Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: 10.0,
            words: words.collect(),
        }
    }

    /// Two seconds of a card, three of a person, two of a card, three of a person.
    fn interview(dir: &Path) -> PathBuf {
        let file = dir.join("interview.mp4");
        let mut cmd = media::ffmpeg_command().unwrap();
        for (color, seconds) in [("black", 2), ("gray", 3), ("black", 2), ("gray", 3)] {
            let picture = format!("color=c={color}:s=160x90:r=30:d={seconds}");
            cmd.args(["-f", "lavfi", "-i", &picture]);
        }
        cmd.args(["-filter_complex", "concat=n=4", "-pix_fmt", "yuv420p"]);
        media::run(cmd.arg(&file)).unwrap();
        file
    }

    #[test]
    fn a_first_cut_neither_begins_nor_flashes_with_a_card() {
        let dir = tempfile::tempdir().unwrap();
        let file = interview(dir.path());
        let t = said(&[(2.2, 2.6), (4.2, 4.8), (7.3, 7.7), (9.0, 9.5)]);
        // A tenth of a second of a card is in the breath before the first word and after the
        // second.
        let mut keep = [(1.9, 5.1), (7.15, 9.7)];
        settle(&file, &t, &mut keep);
        let near = |a: f64, b: f64| (a - b).abs() < 0.02;
        assert!(near(keep[0].0, 2.0) && keep[0].0 >= 2.0, "{keep:?}");
        assert!(near(keep[0].1, 5.0) && keep[0].1 <= 5.0, "{keep:?}");
        // Nothing but the person here: the breath stays.
        assert_eq!(keep[1], (7.15, 9.7));
    }

    #[test]
    fn a_word_over_a_card_stays_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = interview(dir.path());
        // Heard before the person is seen, and still talking when the card is up.
        let t = said(&[(1.95, 2.6), (4.2, 5.1)]);
        let mut keep = [(1.8, 5.2)];
        settle(&file, &t, &mut keep);
        assert_eq!(keep[0], (1.95, 5.1));
        // The card comes with the last breath of the word.
        let t = said(&[(2.2, 2.6), (4.2, 5.03)]);
        let mut keep = [(2.1, 5.2)];
        settle(&file, &t, &mut keep);
        assert!((4.97..5.0).contains(&keep[0].1), "{keep:?}");
    }

    #[test]
    fn a_dark_room_keeps_its_breath() {
        let dir = tempfile::tempdir().unwrap();
        let file = interview(dir.path());
        let t = said(&[(0.5, 0.8), (1.2, 1.5)]);
        let mut keep = [(0.2, 1.7)];
        settle(&file, &t, &mut keep);
        assert_eq!(keep, [(0.2, 1.7)]);
    }

    #[test]
    fn a_cut_beside_another_shot_does_not_flash_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = interview(dir.path());
        let t = said(&[(2.2, 2.6), (3.2, 3.6), (4.2, 4.8)]);
        // No pause at either end; the shots change at 2 and 5 s.
        let mut keep = [(1.85, 3.0), (3.0, 5.15)];
        off_shots(&file, &t, &[2.1, 5.0], &mut keep);
        let near = |a: f64, b: f64| (a - b).abs() < 0.02;
        assert!(near(keep[0].0, 2.0) && keep[0].0 >= 2.0, "{keep:?}");
        assert!(near(keep[1].1, 5.0) && keep[1].1 <= 5.0, "{keep:?}");
        assert_eq!((keep[0].1, keep[1].0), (3.0, 3.0));
        // A word goes on over the change, so it stays.
        let t = said(&[(1.9, 2.6)]);
        let mut keep = [(1.85, 3.0)];
        off_shots(&file, &t, &[2.1], &mut keep);
        assert_eq!(keep, [(1.85, 3.0)]);
    }
}
