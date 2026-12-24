use crate::captions::{MIN_PAGE, word_lead};
use crate::project::{Anim, Animate, CaptionMode, Item, ItemBody, LoopAnim, Word};
use crate::render::math::Pose;

/// Two-frame lead, with 300 ms of tail outside reveal mode. Reveal holds short phrases long
/// enough to read but clears longer phrases at the last word.
pub(super) fn page_span(
    item: &Item,
    words: &[Word],
    fps: f64,
    mode: CaptionMode,
) -> Option<(f64, f64)> {
    let start = (item.start.min(item.start + words.first()?.start) - word_lead(fps)).max(0.0);
    let tail = if mode == CaptionMode::Reveal {
        0.0
    } else {
        0.3
    };
    let end = (item.start + words.last()?.end + tail).max(start + MIN_PAGE);
    Some((start, end))
}

/// Herk Edit Kit's two-frame lead and hard page swaps, with a 300 ms tail.
pub(super) fn active_caption(
    items: &[Item],
    t: f64,
    fps: f64,
    mode: CaptionMode,
) -> Option<(&Item, &[Word])> {
    items
        .iter()
        .filter_map(|item| {
            let ItemBody::Caption(caption) = &item.body else {
                return None;
            };
            let (start, end) = page_span(item, &caption.words, fps, mode)?;
            (t >= start).then_some((item, caption.words.as_slice(), start, end))
        })
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .and_then(|(item, words, _, end)| (t < end).then_some((item, words)))
}

pub(super) fn active_word(words: &[Word], t: f64) -> usize {
    words.iter().rposition(|word| word.start <= t).unwrap_or(0)
}

/// Highlight follows the actual interval, not the previous word during a pause or tail.
pub(super) fn spoken_word(words: &[Word], t: f64) -> Option<usize> {
    words.iter().rposition(|w| w.start <= t && t < w.end)
}

/// Paired asterisks mark accent text. An unmatched asterisk remains literal.
pub(super) fn accents(text: &str) -> Vec<(&str, bool)> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('*') {
        let Some(close) = rest[open + 1..].find('*').map(|i| i + open + 1) else {
            break;
        };
        if open > 0 {
            spans.push((&rest[..open], false));
        }
        if close > open + 1 {
            spans.push((&rest[open + 1..close], true));
        }
        rest = &rest[close + 1..];
    }
    if !rest.is_empty() {
        spans.push((rest, false));
    }
    spans
}

/// What an animation does to something at one moment, on top of where it is.
#[derive(Clone, Copy)]
pub(crate) struct Motion {
    pub alpha: f32,
    pub scale: f32,
    pub scale_x: f32,
    /// Degrees, about the middle.
    pub rotate: f32,
    /// A slide: how much of a slide's length is left, -1 to 1.
    pub x: f32,
    pub y: f32,
    /// An offset in fractions of the canvas width and height.
    pub dx: f32,
    pub dy: f32,
    pub reveal: f32,
    /// Blur radius as a fraction of the canvas height.
    pub blur: f32,
    pub pose: Option<Pose>,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            scale: 1.0,
            scale_x: 1.0,
            rotate: 0.0,
            x: 0.0,
            y: 0.0,
            dx: 0.0,
            dy: 0.0,
            reveal: 1.0,
            blur: 0.0,
            pose: None,
        }
    }
}

impl From<Pose> for Motion {
    fn from(pose: Pose) -> Self {
        Self {
            alpha: pose.opacity,
            reveal: pose.reveal,
            pose: Some(pose),
            ..Self::default()
        }
    }
}

/// Seekable 300 ms motion; cubic ease-out entrances and ease-in exits.
pub(super) fn motion(anim: Anim, progress: f32, exit: bool) -> Motion {
    let p = progress.clamp(0.0, 1.0);
    let visible = if exit {
        1.0 - p.powi(3)
    } else {
        1.0 - (1.0 - p).powi(3)
    };
    // How far in: leaving runs the same move backwards.
    let shown = if exit { 1.0 - p } else { p };
    let mut m = Motion::default();
    match anim {
        Anim::None => {}
        Anim::ZoomIn => {
            m.scale = 0.5 + 0.5 * visible;
            m.alpha = visible;
        }
        Anim::ZoomOut => {
            m.scale = 1.4 - 0.4 * visible;
            m.alpha = visible;
        }
        Anim::Spin => {
            m.rotate = -180.0 * (1.0 - visible);
            m.scale = 0.3 + 0.7 * visible;
            m.alpha = visible;
        }
        Anim::Blur => {
            m.blur = 0.04 * (1.0 - visible);
            m.alpha = visible;
        }
        Anim::Bounce => {
            m.dy = -0.25 * (1.0 - bounce(shown));
            m.alpha = (shown * 4.0).min(1.0);
        }
        Anim::Flip => {
            // Edge-on to face-on, like a card.
            m.scale_x = (visible * std::f32::consts::FRAC_PI_2).sin().max(0.001);
            m.alpha = (shown * 6.0).min(1.0);
        }
        Anim::Fade => m.alpha = visible,
        Anim::Pop => {
            let q = if exit { 1.0 - p } else { p };
            let back = 1.0 + 2.2 * (q - 1.0).powi(3) + 1.2 * (q - 1.0).powi(2);
            m.scale = 0.76 + 0.24 * back;
            m.alpha = visible;
        }
        Anim::SlideUp => {
            m.y = 1.0 - visible;
            m.alpha = visible;
        }
        Anim::SlideDown => {
            m.y = visible - 1.0;
            m.alpha = visible;
        }
        Anim::SlideLeft => {
            m.x = 1.0 - visible;
            m.alpha = visible;
        }
        Anim::SlideRight => {
            m.x = visible - 1.0;
            m.alpha = visible;
        }
        Anim::Typewriter | Anim::Wipe => m.reveal = visible,
    }
    m
}

/// Falls to rest and bounces three times, 0 to 1.
fn bounce(t: f32) -> f32 {
    const K: f32 = 7.5625;
    let (t, floor) = if t < 1.0 / 2.75 {
        (t, 0.0)
    } else if t < 2.0 / 2.75 {
        (t - 1.5 / 2.75, 0.75)
    } else if t < 2.5 / 2.75 {
        (t - 2.25 / 2.75, 0.9375)
    } else {
        (t - 2.625 / 2.75, 0.984375)
    };
    K * t * t + floor
}

/// A clip's [`Animate`] at `local` seconds of an item `duration` long: coming in, the repeating
/// move, or leaving. In and out share a short item half and half.
pub(crate) fn animation(anim: &Animate, local: f64, duration: f64) -> Motion {
    let side = anim.seconds.min(duration * 0.5).max(1e-3);
    let from = if anim.enter == Anim::None { 0.0 } else { side };
    let to = duration - if anim.exit == Anim::None { 0.0 } else { side };
    let mut m = if local < from {
        motion(anim.enter, (local / side) as f32, false)
    } else if local > to {
        motion(anim.exit, ((local - to) / side) as f32, true)
    } else {
        Motion::default()
    };
    repeat(
        &mut m,
        anim.repeat,
        local - from,
        to - from,
        anim.loop_seconds,
    );
    m
}

/// Adds a repeating move `t` seconds into the `window` it runs for. A whole number of rounds fits
/// the window, so it starts and ends at rest.
pub(super) fn repeat(m: &mut Motion, kind: LoopAnim, t: f64, window: f64, period: f64) {
    if kind == LoopAnim::None || !(0.0..=window).contains(&t) || window <= 0.0 {
        return;
    }
    let rounds = (window / period.max(0.05)).round();
    let rounds = if rounds < 1.0 && window > 0.35 * period {
        1.0
    } else {
        rounds
    };
    let phase = (t / window * rounds).fract() as f32;
    let wave = |cycles: f32| (std::f32::consts::TAU * phase * cycles).sin();
    match kind {
        LoopAnim::None => {}
        LoopAnim::Pulse => {
            m.scale *= 1.0 + 0.06 * (1.0 - (std::f32::consts::TAU * phase).cos());
        }
        LoopAnim::Float => m.dy -= 0.015 * wave(1.0),
        LoopAnim::Wiggle => m.rotate += 6.0 * wave(1.0),
        LoopAnim::Spin => m.rotate += 360.0 * phase,
        LoopAnim::Blink => {
            if (0.25..0.75).contains(&phase) {
                m.alpha = 0.0;
            }
        }
        LoopAnim::Shake => {
            m.dx += 0.006 * wave(7.0);
            m.dy += 0.004 * wave(9.0);
        }
    }
}

/// The largest scale a word-pop entrance reaches: the overshoot of `motion(Anim::Pop, ..)`.
/// Caption placement keeps this larger box clear of the face too.
pub(super) fn pop_peak() -> f32 {
    (0..=100)
        .map(|i| motion(Anim::Pop, i as f32 / 100.0, false).scale)
        .fold(1.0, f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Caption;

    fn word(text: &str, start: f64) -> Word {
        Word {
            text: text.into(),
            start,
            end: start + 0.3,
            emphasis: false,
        }
    }

    #[test]
    fn paired_accent_markup_preserves_unicode_and_unmatched_marks() {
        assert_eq!(
            accents("Try *café* now *"),
            vec![("Try ", false), ("café", true), (" now *", false)]
        );
        assert_eq!(
            accents("*one* *two*"),
            vec![("one", true), (" ", false), ("two", true)]
        );
        assert!(accents("").is_empty());
    }

    #[test]
    fn pages_lead_by_two_frames_and_swap_without_overlap() {
        let mut items = vec![
            Item::new(
                "a",
                1.0,
                0.4,
                ItemBody::Caption(Caption {
                    words: vec![word("one", 0.0), word("two", 0.4)],
                }),
            ),
            Item::new(
                "b",
                1.8,
                0.3,
                ItemBody::Caption(Caption {
                    words: vec![word("next", 0.0)],
                }),
            ),
        ];
        fn active(items: &[Item], t: f64) -> Option<(&Item, &[Word])> {
            active_caption(items, t, 30.0, CaptionMode::Highlight)
        }
        assert!(active(&items, 1.0 - 2.0 / 30.0 - 0.0001).is_none());
        assert_eq!(active(&items, 1.0 - 2.0 / 30.0).unwrap().0.id, "a");
        assert_eq!(active(&items, 1.8 - 2.0 / 30.0).unwrap().0.id, "b");
        assert!(active(&items, 2.401).is_none());
        let words = vec![word("one", 0.0), word("two", 0.4)];
        assert_eq!(active_word(&words, -0.05), 0);
        assert_eq!(active_word(&words, 0.4), 1);
        if let ItemBody::Caption(c) = &mut items[0].body {
            c.words.last_mut().unwrap().end = 10.0;
        }
        assert!(
            active_caption(&items, 2.401, 30.0, CaptionMode::Highlight).is_none(),
            "an old page must never reappear"
        );
    }

    #[test]
    fn motion_is_seekable_and_ends_at_rest() {
        for a in [
            Anim::Fade,
            Anim::Pop,
            Anim::SlideUp,
            Anim::SlideDown,
            Anim::SlideLeft,
            Anim::SlideRight,
            Anim::Typewriter,
            Anim::Wipe,
        ] {
            let end = motion(a, 1.0, false);
            assert_eq!(
                (end.alpha, end.scale, end.x, end.y, end.reveal),
                (1.0, 1.0, 0.0, 0.0, 1.0)
            );
        }
        assert!(motion(Anim::Pop, 0.7, false).scale > 1.0);
    }

    fn state(m: Motion) -> [f32; 9] {
        [
            m.alpha, m.scale, m.scale_x, m.rotate, m.x, m.y, m.dx, m.dy, m.reveal,
        ]
    }

    const REST: [f32; 9] = [1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];

    fn at_rest(m: Motion) -> bool {
        state(m).iter().zip(REST).all(|(a, b)| {
            let turns = (a - b).rem_euclid(360.0);
            (a - b).abs() < 1e-3 || turns.min(360.0 - turns) < 1e-3
        }) && m.blur.abs() < 1e-6
    }

    #[test]
    fn every_animation_comes_to_rest_and_every_loop_closes() {
        for anim in Anim::ALL {
            assert!(at_rest(motion(*anim, 1.0, false)), "{anim:?} in");
            assert!(at_rest(motion(*anim, 0.0, true)), "{anim:?} out");
            // Leaving is the entrance backwards.
            let (a, b) = (motion(*anim, 0.3, false), motion(*anim, 0.7, true));
            for (a, b) in state(a).into_iter().zip(state(b)) {
                assert!((a - b).abs() < 1e-4, "{anim:?}: {a} and {b}");
            }
        }
        for kind in LoopAnim::ALL {
            let clip = Animate {
                repeat: *kind,
                enter: Anim::Fade,
                exit: Anim::Fade,
                seconds: 0.5,
                loop_seconds: 1.2,
            };
            // The loop runs from 0.5 s to 4.1 s of 4.6: at both ends it is at rest.
            for t in [0.5, 4.1 - 1e-9] {
                assert!(at_rest(animation(&clip, t, 4.6)), "{kind:?} at {t}");
            }
            let moved = (0..=108).any(|i| !at_rest(animation(&clip, 0.5 + i as f64 / 30.0, 4.6)));
            assert_eq!(moved, *kind != LoopAnim::None, "{kind:?}");
        }
    }

    #[test]
    fn in_and_out_never_overlap_on_a_short_item() {
        let clip = Animate {
            enter: Anim::ZoomIn,
            exit: Anim::SlideUp,
            seconds: 3.0,
            ..Animate::default()
        };
        let entering = animation(&clip, 0.2, 1.0);
        assert!(entering.scale < 1.0 && entering.y == 0.0);
        assert!(at_rest(animation(&clip, 0.5, 1.0)));
        let leaving = animation(&clip, 0.8, 1.0);
        assert!(leaving.y > 0.0 && leaving.scale == 1.0);
    }
}
