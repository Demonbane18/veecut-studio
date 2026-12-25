//! The masks of the frames between two looks of the network. Every part of a picture is found again
//! in the pictures looked at before and after it, and brings its piece of their masks along. Only
//! where that does not explain what is seen the network looks again.

use anyhow::Result;

use super::Size;

/// Pixels from one block to the next. A block is twice as wide, so every pixel is in four.
const STEP: usize = 8;
const SIDE: usize = 2 * STEP;
/// How far the smallest pictures are searched, in their pixels.
const FAR: i32 = 8;
/// What a pixel away from the expected place costs, in light summed over a block. Keeps the sky
/// and a white wall from wandering.
const STRAY: u32 = 32;

/// A block that was found with its light this far off, on average, is another one.
const OTHER: f32 = 8.0;
/// The network looks again when nothing explains a block and the masks before and after it differ
/// by more than this on average.
const UNSURE: f32 = 51.0;

/// Fills the masks between the first and the last of `masks`, both known. `light` has the same
/// frames, in rows `w` pixels wide. `look` asks the network for the mask of one of them.
pub(super) fn fill(
    masks: &mut [Option<Vec<u8>>],
    light: &[&[u8]],
    w: usize,
    look: &mut dyn FnMut(usize) -> Result<Vec<u8>>,
) -> Result<()> {
    if masks.len() < 3 {
        return Ok(());
    }
    let scales: Vec<Scales> = light.iter().map(|light| Scales::new(light, w)).collect();
    fill_between(masks, &scales, look)
}

fn fill_between(
    masks: &mut [Option<Vec<u8>>],
    light: &[Scales],
    look: &mut dyn FnMut(usize) -> Result<Vec<u8>>,
) -> Result<()> {
    let last = masks.len() - 1;
    if last < 2 {
        return Ok(());
    }
    let (Some(a), Some(b)) = (&masks[0], &masks[last]) else {
        unreachable!("the ends are known");
    };
    let middle = last / 2;
    // The one in the middle is the hardest.
    let frames = std::iter::once(middle).chain((1..last).filter(|i| *i != middle));
    let made: Option<Vec<(usize, Vec<u8>)>> = frames
        .map(|i| {
            let before = Carried::new(a, &light[0], &light[i]);
            let after = Carried::new(b, &light[last], &light[i]);
            let share = i as f32 / last as f32;
            // Between two frames that were looked at there is little left to go wrong.
            let sure = last == 2 || before.agrees_with(&after, light[i].size());
            sure.then(|| (i, before.with(&after, share)))
        })
        .collect();
    if let Some(made) = made {
        for (i, mask) in made {
            masks[i] = Some(mask);
        }
        return Ok(());
    }
    masks[middle] = Some(look(middle)?);
    fill_between(&mut masks[..=middle], &light[..=middle], look)?;
    fill_between(&mut masks[middle..], &light[middle..], &mut |i| {
        look(middle + i)
    })
}

/// A mask taken along to another frame: for each pixel what its blocks say, and how much that
/// weighs.
struct Carried {
    shifts: Vec<Shift>,
    sum: Vec<f32>,
    weight: Vec<f32>,
}

impl Carried {
    fn new(mask: &[u8], from: &Scales, to: &Scales) -> Carried {
        let (w, h) = to.size();
        let (cols, _) = blocks((w, h));
        let shifts = shifts(to, from);
        let (mut sum, mut weight) = (vec![0.0; w * h], vec![0.0; w * h]);
        for (i, shift) in shifts.iter().enumerate() {
            let (col, row) = (i % cols, i / cols);
            let trust = |apart: f32| 1.0 / (1.0 + (apart / OTHER).powi(2));
            // Less towards the block's sides, where the next one takes over.
            let tent = |at: usize, block: usize| {
                STEP as f32 - ((at as f32 + 0.5) - (block as f32 + 0.5) * STEP as f32).abs()
            };
            let x = around(col, w);
            for y in around(row, h) {
                let start = (y as i32 + shift.y) as usize * w;
                let start = start + (x.start as i32 + shift.x) as usize;
                let then = start..start + x.len();
                let now = y * w + x.start..y * w + x.end;
                let strong = trust(shift.miss) * tent(y, row);
                let light = from.light()[then.clone()]
                    .iter()
                    .zip(&to.light()[now.clone()]);
                let sums = sum[now.clone()].iter_mut().zip(&mut weight[now]);
                let pixels = x.clone().zip(&mask[then]).zip(light).zip(sums);
                for (((at, mask), (a, b)), (sum, weight)) in pixels {
                    // A block at somebody's edge is part them and part wall, and only one of the
                    // two is where the block was found.
                    let strong = strong * tent(at, col) * trust(f32::from(a.abs_diff(*b)));
                    *sum += strong * f32::from(*mask);
                    *weight += strong;
                }
            }
        }
        Carried {
            shifts,
            sum,
            weight,
        }
    }

    /// False when somewhere neither found what is there, and they say different things about it.
    fn agrees_with(&self, other: &Carried, (w, h): Size) -> bool {
        let (cols, _) = blocks((w, h));
        for (i, (one, two)) in self.shifts.iter().zip(&other.shifts).enumerate() {
            if one.miss.min(two.miss) <= OTHER {
                continue;
            }
            let (x, rows) = (around(i % cols, w), around(i / cols, h));
            let pixels = (x.len() * rows.len()) as f32;
            let apart: f32 = rows
                .flat_map(|y| y * w + x.start..y * w + x.end)
                .map(|p| (self.sum[p] / self.weight[p] - other.sum[p] / other.weight[p]).abs())
                .sum();
            if apart > UNSURE * pixels {
                return false;
            }
        }
        true
    }

    /// The mask of a frame `share` of the way from this one's to the `other`'s.
    fn with(&self, other: &Carried, share: f32) -> Vec<u8> {
        let one = self.sum.iter().zip(&self.weight);
        let two = other.sum.iter().zip(&other.weight);
        let mix = |((s1, w1), (s2, w2)): ((&f32, &f32), (&f32, &f32))| {
            let sum = s1 * (1.0 - share) + s2 * share;
            (sum / (w1 * (1.0 - share) + w2 * share) + 0.5) as u8
        };
        one.zip(two).map(mix).collect()
    }
}

/// A picture's light and its halves, the largest first.
struct Scales(Vec<(Size, Vec<u8>)>);

impl Scales {
    /// `light` has rows `w` pixels wide.
    fn new(light: &[u8], w: usize) -> Scales {
        let mut all = vec![((w, light.len() / w), light.to_vec())];
        while let ((w, h), from) = &all[all.len() - 1]
            && all.len() < 3
            && w.min(h) / 2 >= SIDE
        {
            let mut half = Vec::with_capacity(from.len() / 4);
            for two in from.chunks_exact(2 * w) {
                let (one, two) = two.split_at(*w);
                let squares = one.as_chunks::<2>().0.iter().zip(two.as_chunks::<2>().0);
                half.extend(squares.map(|(a, b)| {
                    let sum = u16::from(a[0]) + u16::from(a[1]) + u16::from(b[0]) + u16::from(b[1]);
                    ((sum + 2) / 4) as u8
                }));
            }
            let size = (w / 2, h / 2);
            all.push((size, half));
        }
        Scales(all)
    }

    fn size(&self) -> Size {
        self.0[0].0
    }

    fn light(&self) -> &[u8] {
        &self.0[0].1
    }
}

/// Where a block of one picture is in another.
#[derive(Clone, Copy, Debug, Default)]
struct Shift {
    x: i32,
    y: i32,
    /// How different the light is there, on average.
    miss: f32,
}

/// One block and the picture it is looked for in.
struct Search<'a> {
    to: &'a [u8],
    from: &'a [u8],
    size: Size,
    /// The block's corner; at the border it is moved inside.
    at: (usize, usize),
    best: (u32, i32, i32),
}

impl Search<'_> {
    /// Light summed over the block's difference from what is `x`, `y` away.
    fn apart(&self, x: i32, y: i32) -> u32 {
        let w = self.size.0;
        let to = self.at.1 * w + self.at.0;
        let from = (self.at.1 as i32 + y) as usize * w + (self.at.0 as i32 + x) as usize;
        let row = |of: &[u8], from: usize| -> [u8; SIDE] {
            of[from..][..SIDE].try_into().expect("a row of a block")
        };
        (0..SIDE)
            .map(|line| {
                let (a, b) = (row(self.to, to + line * w), row(self.from, from + line * w));
                let line: u16 = a
                    .iter()
                    .zip(&b)
                    .map(|(a, b)| u16::from(a.abs_diff(*b)))
                    .sum();
                u32::from(line)
            })
            .sum()
    }

    /// Takes the place `x`, `y` away when it fits better, also counting how far it is from
    /// `expected`.
    fn attempt(&mut self, (x, y): (i32, i32), expected: (i32, i32)) {
        let inside =
            |at: usize, by: i32, all: usize| (0..=(all - SIDE) as i32).contains(&(at as i32 + by));
        if inside(self.at.0, x, self.size.0) && inside(self.at.1, y, self.size.1) {
            let stray = x.abs_diff(expected.0) + y.abs_diff(expected.1);
            let cost = self.apart(x, y) + stray * STRAY;
            if cost < self.best.0 {
                self.best = (cost, x, y);
            }
        }
    }
}

/// Columns and rows of blocks in a picture.
fn blocks((w, h): Size) -> Size {
    (w.div_ceil(STEP), h.div_ceil(STEP))
}

/// The pixels in one direction that a block covers, of `all` there are.
fn around(block: usize, all: usize) -> std::ops::Range<usize> {
    let middle = block * STEP + STEP / 2;
    middle.saturating_sub(STEP)..(middle + STEP).min(all)
}

/// Finds every block of `to` in `from`, row by row: far in the smallest pictures, then around
/// there in the larger ones.
fn shifts(to: &Scales, from: &Scales) -> Vec<Shift> {
    let mut found: Vec<Shift> = Vec::new();
    let mut found_size = (0, 0);
    for ((size, to), (_, from)) in to.0.iter().zip(&from.0).rev() {
        let (cols, rows) = blocks(*size);
        let mut next = Vec::with_capacity(cols * rows);
        for (row, col) in (0..rows).flat_map(|row| (0..cols).map(move |col| (row, col))) {
            let corner = |block: usize, all: usize| around(block, all).start.min(all - SIDE);
            let mut search = Search {
                to,
                from,
                size: *size,
                at: (corner(col, size.0), corner(row, size.1)),
                best: (u32::MAX, 0, 0),
            };
            let first = found.is_empty();
            let mut expected = (0, 0);
            if !first {
                let near = |x: usize, y: usize| {
                    let (x, y) = (x.min(found_size.0 - 1), y.min(found_size.1 - 1));
                    let shift = found[y * found_size.0 + x];
                    (shift.x * 2, shift.y * 2)
                };
                let (x, y) = (col / 2, row / 2);
                expected = near(x, y);
                for at in [
                    expected,
                    near(x + 1, y),
                    near(x.saturating_sub(1), y),
                    near(x, y + 1),
                    near(x, y.saturating_sub(1)),
                    (0, 0),
                ] {
                    search.attempt(at, expected);
                }
            }
            if first {
                for y in -FAR..=FAR {
                    for x in -FAR..=FAR {
                        search.attempt((x, y), expected);
                    }
                }
            }
            for _ in 0..if first { 0 } else { 2 } {
                let (_, x, y) = search.best;
                for (dy, dx) in (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dy, dx))) {
                    search.attempt((x + dx, y + dy), expected);
                }
            }
            let (_, x, y) = search.best;
            next.push(Shift {
                x,
                y,
                miss: search.apart(x, y) as f32 / (SIDE * SIDE) as f32,
            });
        }
        (found, found_size) = (next, (cols, rows));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 384;
    const H: usize = 192;

    /// Hills and grass: every spot looks a little different.
    fn ground(x: usize, y: usize) -> u8 {
        let wave = |x: usize, by: f32| (x as f32 / by).sin() * 18.0;
        (110.0 + wave(x * 3 + y, 19.0) + wave(x + 5 * y, 31.0) + wave(2 * x, 7.0)) as u8
    }

    /// A person of 100 pixels, `left` from the left, in front of it: their light and their mask.
    fn person(left: usize) -> (Vec<u8>, Vec<u8>) {
        let on = |i: usize| (left..left + 100).contains(&(i % W)) && i / W >= 40;
        let light = |i: usize| match on(i) {
            true => 255 - ground(i % W - left, i / W) / 2,
            false => ground(i % W, i / W),
        };
        let mask = |i: usize| if on(i) { 255 } else { 0 };
        let all = 0..W * H;
        (all.clone().map(light).collect(), all.map(mask).collect())
    }

    /// Fills eight frames in which the person is at `place`. Returns the frames looked at and the
    /// largest share of pixels that are wrong in one.
    fn run(place: &dyn Fn(usize) -> usize, said: &dyn Fn(usize) -> Vec<u8>) -> (Vec<usize>, f64) {
        let light: Vec<Vec<u8>> = (0..9).map(|i| person(place(i)).0).collect();
        let light: Vec<&[u8]> = light.iter().map(Vec::as_slice).collect();
        let mut masks = vec![None; 9];
        (masks[0], masks[8]) = (Some(said(0)), Some(said(8)));
        let mut looks = Vec::new();
        fill(&mut masks, &light, W, &mut |i| {
            looks.push(i);
            Ok(said(i))
        })
        .unwrap();
        looks.sort();
        let wrong = |(i, mask): (usize, &Option<Vec<u8>>)| {
            let truth = person(place(i)).1;
            let pairs = mask.as_ref().unwrap().iter().zip(&truth);
            pairs.filter(|(a, b)| a.abs_diff(**b) > 128).count() as f64 / (W * H) as f64
        };
        let worst = masks.iter().enumerate().map(wrong).fold(0.0, f64::max);
        (looks, worst)
    }

    #[test]
    fn a_mask_goes_along_with_a_person_who_moves() {
        let place = |i: usize| 40 + 4 * i;
        let (looks, wrong) = run(&place, &|i| person(place(i)).1);
        assert!(looks.is_empty(), "{looks:?}");
        assert!(wrong < 0.01, "{wrong}");
    }

    #[test]
    fn the_network_looks_again_where_somebody_was_not_seen_before() {
        // They jump right across the picture between the fourth frame and the fifth.
        let place = |i: usize| if i < 5 { 10 } else { 250 };
        let (looks, wrong) = run(&place, &|i| person(place(i)).1);
        assert!(wrong < 0.01, "{wrong}, looked at {looks:?}");
        // Changing its mind about a still picture is no motion.
        let (looks, _) = run(&|_| 90, &|i| person(if i == 0 { 90 } else { 200 }).1);
        assert!(looks.is_empty(), "{looks:?}");
    }
}
