//! What turns the network's small, separate masks into finished ones: agreement with the frames
//! around, and edges that follow the picture. No model-specific code. Pixels are bytes; "light" is
//! how bright the picture is.

use super::Size;

/// One frame on its way to its mask.
pub(super) struct Frame {
    /// The picture's light at the size of the network's mask, and at that of the finished one.
    pub small: Vec<u8>,
    pub large: Vec<u8>,
    /// The network's mask, or one filled in.
    pub mask: Vec<u8>,
}

/// Pixels of the small mask that are looked at around each one.
const RADIUS: usize = 4;
/// Two frames whose light differs by this much around a pixel have nothing to say to each other
/// about it.
const OTHER: f32 = 10.0;
/// Keeps the texture of a shirt or a wall out of the mask.
const CALM: f32 = 0.001;
/// What the network leaves just above nothing and just below everything is noise.
const HAZE: f32 = 0.03;

/// Makes a frame's finished mask. Keeps its working arrays from frame to frame.
pub(super) struct Finish {
    /// Of the small mask.
    size: Size,
    mask: Vec<f32>,
    squares: Vec<f32>,
    total: Vec<f32>,
    light: Vec<f32>,
    mean_i: Vec<f32>,
    mean_p: Vec<f32>,
    a: Vec<f32>,
    b: Vec<f32>,
    work: Vec<f32>,
    sums: Vec<f32>,
}

impl Finish {
    pub(super) fn new(size: Size) -> Self {
        let none = || vec![0.0; size.0 * size.1];
        Self {
            size,
            mask: none(),
            squares: none(),
            total: none(),
            light: none(),
            mean_i: none(),
            mean_p: none(),
            a: none(),
            b: none(),
            work: none(),
            sums: vec![0.0; size.0],
        }
    }

    /// Draws the mask of `frame` into `out`, whose rows are `w` pixels wide. `near` are the frames
    /// around it.
    pub(super) fn draw<'a>(
        &mut self,
        frame: &Frame,
        near: impl Iterator<Item = &'a Frame>,
        out: &mut [u8],
        w: usize,
    ) {
        self.agree(frame, near);
        self.guide(&frame.small);
        enlarge(&self.mean_i, &self.mean_p, self.size, &frame.large, out, w);
    }

    /// Where the picture stands still the mask is the average over `near`, so what the network
    /// takes for a person in every other frame does not flicker. Where the masks contradict each
    /// other most of them win: half a person is not there. Where the picture moves, the frame's
    /// own mask stays.
    fn agree<'a>(&mut self, frame: &Frame, near: impl Iterator<Item = &'a Frame>) {
        let (w, h) = self.size;
        for (to, from) in self.mask.iter_mut().zip(&frame.mask) {
            *to = f32::from(*from) / 255.0;
        }
        for (square, v) in self.squares.iter_mut().zip(&self.mask) {
            *square = v * v;
        }
        self.total.fill(1.0);
        for other in near {
            let light = frame.small.iter().zip(&other.small);
            for (to, (a, b)) in self.work.iter_mut().zip(light) {
                *to = f32::from(a.abs_diff(*b));
            }
            mean(&self.work, &mut self.a, &mut self.sums, w, h);
            let sums = (self.mask.iter_mut()).zip(self.squares.iter_mut().zip(&mut self.total));
            for ((sum, (squares, total)), (apart, mask)) in sums.zip(self.a.iter().zip(&other.mask))
            {
                let weight = (1.0 - apart / OTHER).max(0.0);
                let v = f32::from(*mask) / 255.0;
                *sum += weight * v;
                *squares += weight * v * v;
                *total += weight;
            }
        }
        let sums = (self.mask.iter_mut()).zip(self.squares.iter().zip(&self.total));
        for (v, (squares, total)) in sums {
            let mean = *v / total;
            // 0 where all agree, also on a soft edge, and 0.25 where half say yes and half no.
            let quarrel = (squares / total - mean * mean).max(0.0);
            let most = ((mean - 0.5) * 3.0 + 0.5).clamp(0.0, 1.0);
            *v = mean + (most - mean) * (quarrel * 8.0).min(1.0);
        }
    }

    /// A guided filter: within a few pixels the mask becomes a straight function of the light, so
    /// its edge lands on the picture's. The function is found on the small picture and drawn with
    /// the large one, which looks the same as doing it all large (He and Sun, "Fast Guided
    /// Filter", 2015). Leaves its slope in `mean_i` and its height in `mean_p`.
    fn guide(&mut self, light: &[u8]) {
        let (w, h) = self.size;
        let Self {
            mask,
            light: i,
            mean_i,
            mean_p,
            a,
            b,
            work,
            sums,
            ..
        } = self;
        for (to, from) in i.iter_mut().zip(light) {
            *to = f32::from(*from) / 255.0;
        }
        let mut mean = |from: &[f32], to: &mut [f32]| mean(from, to, sums, w, h);
        mean(i, mean_i);
        mean(mask, mean_p);
        for (v, i) in work.iter_mut().zip(&*i) {
            *v = i * i;
        }
        mean(work, a);
        for ((v, i), p) in work.iter_mut().zip(&*i).zip(&*mask) {
            *v = i * p;
        }
        mean(work, b);
        for j in 0..mask.len() {
            let spread = (a[j] - mean_i[j] * mean_i[j]).max(0.0);
            a[j] = (b[j] - mean_i[j] * mean_p[j]) / (spread + CALM);
            b[j] = mean_p[j] - a[j] * mean_i[j];
        }
        mean(a, mean_i);
        mean(b, mean_p);
    }
}

/// The mean of the pixels up to `RADIUS` away, of those there are.
fn mean(from: &[f32], to: &mut [f32], sums: &mut [f32], w: usize, h: usize) {
    const R: usize = RADIUS;
    sums.fill(0.0);
    let row = |y: usize| &from[y * w..][..w];
    let add = |y: usize, sign: f32, sums: &mut [f32]| {
        for (sum, v) in sums.iter_mut().zip(row(y)) {
            *sum += sign * v;
        }
    };
    for y in 0..R.min(h) {
        add(y, 1.0, sums);
    }
    for y in 0..h {
        if y + R < h {
            add(y + R, 1.0, sums);
        }
        if y > R {
            add(y - R - 1, -1.0, sums);
        }
        let rows = ((y + R + 1).min(h) - y.saturating_sub(R)) as f32;
        let mut sum: f32 = sums[..R.min(w)].iter().sum();
        for (x, out) in to[y * w..][..w].iter_mut().enumerate() {
            if x + R < w {
                sum += sums[x + R];
            }
            if x > R {
                sum -= sums[x - R - 1];
            }
            let columns = ((x + R + 1).min(w) - x.saturating_sub(R)) as f32;
            *out = sum / (rows * columns);
        }
    }
}

/// `a * light + b`, with `a` and `b` enlarged to the size of `light`.
fn enlarge(a: &[f32], b: &[f32], (sw, sh): Size, light: &[u8], out: &mut [u8], w: usize) {
    let h = out.len() / w;
    // Pixel centres on pixel centres.
    let place = |i: usize, small: usize, large: usize| {
        let at = (i as f32 + 0.5) * small as f32 / large as f32 - 0.5;
        let at = at.clamp(0.0, (small - 1) as f32);
        (at as usize, (at as usize + 1).min(small - 1), at.fract())
    };
    let columns: Vec<_> = (0..w).map(|x| place(x, sw, w)).collect();
    let mut line = vec![(0.0f32, 0.0f32); sw];
    let rows = light.chunks_exact(w).zip(out.chunks_exact_mut(w));
    for (y, (light, out)) in rows.enumerate() {
        let (y0, y1, share) = place(y, sh, h);
        let mix = |v: &[f32], x: usize| {
            let (one, two) = (v[y0 * sw + x], v[y1 * sw + x]);
            one + (two - one) * share
        };
        for (x, at) in line.iter_mut().enumerate() {
            *at = (mix(a, x), mix(b, x));
        }
        for ((out, &i), &(x0, x1, share)) in out.iter_mut().zip(light).zip(&columns) {
            let (one, two) = (line[x0], line[x1]);
            let a = one.0 + (two.0 - one.0) * share;
            let b = one.1 + (two.1 - one.1) * share;
            let v = (a * f32::from(i) / 255.0 + b - HAZE) / (1.0 - 2.0 * HAZE);
            *out = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bright bar on black, `left` pixels from the left.
    fn bar(w: usize, h: usize, left: usize) -> Vec<u8> {
        let on = |i: usize| (left..left + 10).contains(&(i % w));
        (0..w * h).map(|i| if on(i) { 255 } else { 0 }).collect()
    }

    fn frame(small: Vec<u8>, mask: Vec<u8>) -> Frame {
        let large = small.clone();
        Frame { small, large, mask }
    }

    #[test]
    fn a_still_picture_has_a_still_mask_and_a_moving_one_its_own() {
        let (w, h) = (64, 32);
        let mut finish = Finish::new((w, h));
        let mut middle = |now: &Frame, near: &[Frame]| {
            let mut out = vec![0; w * h];
            finish.draw(now, near.iter(), &mut out, w);
            out[16 * w + 25]
        };
        let (on, off) = (vec![255; w * h], vec![0; w * h]);
        // Of nine looks at the same picture most decide, whatever this one says.
        let still = |mask: &Vec<u8>| frame(vec![90; w * h], mask.clone());
        let looks = |yes: usize| -> Vec<Frame> {
            let mask = |i| if i < yes { &on } else { &off };
            (0..8).map(|i| still(mask(i))).collect()
        };
        assert_eq!(middle(&still(&off), &looks(7)), 255);
        assert_eq!(middle(&still(&on), &looks(2)), 0);
        // A soft edge that all agree about stays soft.
        let half = still(&vec![128; w * h]);
        let near: Vec<Frame> = (0..8).map(|_| still(&half.mask)).collect();
        assert!((126..=130).contains(&middle(&half, &near)));
        // The bar has left: what was there before does not count.
        let near: Vec<Frame> = (0..7).map(|_| frame(bar(w, h, 20), on.clone())).collect();
        assert_eq!(middle(&frame(bar(w, h, 45), off), &near), 0);
    }

    #[test]
    fn the_edge_of_the_mask_moves_to_the_edge_of_the_picture() {
        // The person is the bright left half. The network's mask ends two pixels early and soft.
        let (w, h) = (32, 32);
        let light = |w: usize, i: usize| if i % w < w / 2 { 230 } else { 25 };
        let seen = Frame {
            small: (0..w * h).map(|i| light(w, i)).collect(),
            large: (0..w * h * 16).map(|i| light(w * 4, i)).collect(),
            mask: (0..w * h)
                .map(|i| ((1.0 - ((i % w) as f32 - 12.0) / 4.0) * 255.0).clamp(0.0, 255.0) as u8)
                .collect(),
        };
        let mut out = vec![0; seen.large.len()];
        Finish::new((w, h)).draw(&seen, std::iter::empty(), &mut out, w * 4);
        let row = &out[60 * w * 4..][..w * 4];
        // Half of the mask's own soft edge is left; the step is where the picture has its own.
        assert!(row[63] > 130 && row[64] < 10, "{:?}", &row[52..76]);
        assert!(row[..30].iter().all(|v| *v > 250) && row[90..].iter().all(|v| *v < 3));
    }

    #[test]
    fn a_flat_mask_stays_flat_up_to_the_border() {
        let light: Vec<u8> = (0..48 * 24).map(|i| (i * 7 % 11 * 23) as u8).collect();
        let mut out = vec![0; 48 * 24];
        let seen = frame(light, vec![128; 48 * 24]);
        Finish::new((48, 24)).draw(&seen, std::iter::empty(), &mut out, 48);
        assert!(out.iter().all(|v| (126..=130).contains(v)), "{out:?}");
    }
}
