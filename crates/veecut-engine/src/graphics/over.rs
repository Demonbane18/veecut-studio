//! Texts that lie on other texts, where nobody can read either.

use serde::Serialize;
use serde_json::json;

use super::clear::{clear_text, overlap, text_frame};
use crate::ops::Op;
use crate::project::{Item, ItemBody, Project, Rect, Text, TextPreset};

/// Share of the smaller text that may touch before one lies on the other. There is room around the
/// letters, so two lines of a name tag touch and are still easy to read.
const TOUCH: f32 = 0.3;

/// A text that lies on another one while both are to be seen.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CoveredText {
    pub item: String,
    /// The text it lies on.
    pub over: String,
    /// What that one says.
    pub says: String,
    pub start: f64,
    pub end: f64,
    /// The op that moves `item` off, when there is room elsewhere.
    pub fix: Option<Op>,
}

fn text_of(item: &Item) -> Option<&Text> {
    match &item.body {
        // A mega word stands behind the speaker and is meant to have things in front of it.
        ItemBody::Text(text) if text.preset != TextPreset::Mega => Some(text),
        _ => None,
    }
}

/// Which of these texts lie on another text, and how to move them off. Each pair is named once.
pub fn covered_texts(project: &Project, items: &[String]) -> Vec<CoveredText> {
    let canvas = &project.canvas;
    let frame = |text: &Text| match text.preset {
        TextPreset::BlackCard => Some(Rect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }),
        _ => text_frame(text, canvas),
    };
    let lies_on = |a: Rect, b: Rect| overlap(a, b) > TOUCH * (a.w * a.h).min(b.w * b.h);
    let texts: Vec<(&Item, &Text)> = (project.tracks.iter())
        .filter(|track| !track.hidden)
        .flat_map(|track| &track.items)
        .filter_map(|item| Some((item, text_of(item)?)))
        .collect();
    let mut found: Vec<CoveredText> = Vec::new();
    for &(item, text) in texts.iter().filter(|(item, _)| items.contains(&item.id)) {
        let with = |other: &Item| (item.start.max(other.start), item.end().min(other.end()));
        let known = |other: &Item| {
            let mut pairs = found.iter();
            pairs.any(|pair| pair.item == other.id && pair.over == item.id)
        };
        let mut others = texts.iter().filter(|(other, _)| {
            let (from, to) = with(other);
            other.id != item.id && to - from > canvas.frame() && !known(other)
        });
        // Measured only when there is a text at the same time.
        let Some(first) = others.next() else { continue };
        let Some(place) = frame(text) else { continue };
        let others: Vec<_> = std::iter::once(first)
            .chain(others)
            .filter_map(|&(other, words)| Some((other, words, frame(words)?)))
            .collect();
        let under: Vec<_> = (others.iter())
            .filter(|(_, _, taken)| lies_on(place, *taken))
            .collect();
        if under.is_empty() {
            continue;
        }
        let mut rest = project.clone();
        for track in &mut rest.tracks {
            track.items.retain(|other| other.id != item.id);
        }
        let mut moved = text.clone();
        clear_text(&rest, &mut moved, (item.start, item.end()), false);
        let free = frame(&moved).is_some_and(|to| others.iter().all(|o| !lies_on(to, o.2)));
        let fix = moved.position.filter(|_| free).map(|to| {
            let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
            Op::Patch {
                item: item.id.clone(),
                patch: json!({"position": {"x": round(to.x), "y": round(to.y)}}),
            }
        });
        let pairs = under.into_iter().map(|(other, words, _)| {
            let (start, end) = with(other);
            CoveredText {
                item: item.id.clone(),
                over: other.id.clone(),
                says: words.text.replace('*', ""),
                start,
                end,
                fix: fix.clone(),
            }
        });
        let pairs: Vec<_> = pairs.collect();
        found.extend(pairs);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::apply;
    use crate::project::{Canvas, VideoKind};

    #[test]
    fn a_title_on_another_title_is_named_with_a_way_out() {
        let mut p = Project::new("promo", VideoKind::Promo, Canvas::vertical());
        let mut add = |text: &str, preset: &str, y: Option<f64>, start: f64| {
            let mut op = json!({"op": "add_text", "text": text, "preset": preset,
                "start": start, "duration": 2.0});
            if let Some(y) = y {
                op["position"] = json!({"x": 0.5, "y": y});
            }
            let op: Op = serde_json::from_value(op).unwrap();
            let id = apply(&mut p, &op).unwrap().items.remove(0);
            (id.clone(), covered_texts(&p, &[id]), p.clone())
        };
        let (first, alone, _) = add("Built piece by piece", "title", Some(0.5), 1.0);
        assert!(alone.is_empty());
        let (_, beside, _) = add("Under it", "title", Some(0.8), 1.0);
        assert!(beside.is_empty(), "{beside:?}");
        let (_, later, _) = add("Then this", "title", Some(0.5), 3.0);
        assert!(later.is_empty(), "{later:?}");
        let (second, on, mut after) = add("A closer look", "title", Some(0.5), 0.0);
        let [pair] = on.as_slice() else {
            panic!("{on:?}")
        };
        assert_eq!((&pair.item, &pair.over), (&second, &first));
        assert_eq!((pair.start, pair.end), (1.0, 2.0));
        // Both of a pair in one list of ops are one thing to repair.
        let both = [first.clone(), second.clone()];
        assert_eq!(covered_texts(&after, &both).len(), 1);
        apply(&mut after, pair.fix.as_ref().unwrap()).unwrap();
        assert!(covered_texts(&after, &both).is_empty());
        // A card fills the picture, and what is written over it stays.
        let (_, on, _) = add("Three days left", "black_card", None, 1.5);
        assert!(on.iter().any(|pair| pair.over == first), "{on:?}");
        assert!(on.iter().all(|pair| pair.fix.is_none()));
    }
}
