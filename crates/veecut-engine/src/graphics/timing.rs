use crate::captions::{MIN_PAGE, word_lead};
use crate::project::{Anim, CaptionMode, Item, ItemBody, Word};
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

#[derive(Clone, Copy)]
pub(super) struct Motion {
    pub alpha: f32,
    pub scale: f32,
    pub x: f32,
    pub y: f32,
    pub reveal: f32,
    pub pose: Option<Pose>,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            scale: 1.0,
            x: 0.0,
            y: 0.0,
            reveal: 1.0,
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
    let mut m = Motion::default();
    match anim {
        Anim::None
        // Not drawn yet: the text is simply there.
        | Anim::ZoomIn
        | Anim::ZoomOut
        | Anim::Spin
        | Anim::Blur
        | Anim::Bounce
        | Anim::Flip => {}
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
}
