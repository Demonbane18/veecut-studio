//! The moving background of a video without a camera: its colors, whether it moves, and whether it
//! is there.

use anyhow::Result;
use serde_json::json;

use super::{Edit, Report, nothing};
use crate::ops::{self, Op};
use crate::project::{Backdrop, Color, SCENERY};
use crate::recipes::scenery;
use crate::recipes::subjects::Topic;

/// The colors by the name people call them. Black is plain.
fn colors(name: &str) -> Option<Topic> {
    Some(match name {
        "red" => Topic::Home,
        "green" => Topic::Money,
        "blue" => Topic::Tech,
        "night" => Topic::Sky,
        "forest" => Topic::Nature,
        "orange" => Topic::Food,
        "teal" => Topic::Body,
        "pink" => Topic::People,
        "gray" => Topic::Work,
        _ => return None,
    })
}

pub(super) fn dress(edit: &mut Edit) -> Result<Report> {
    let (color, motion) = (edit.values.choice("color"), edit.values.choice("motion"));
    if !edit.p.main().items.is_empty() {
        return nothing(
            "The moving background is for videos without a camera. Fill the sides colors what is beside yours.",
        );
    }
    let was = edit.p.clone();
    let discs = was.track(SCENERY).is_some();
    let colored = matches!(was.canvas.backdrop, Some(Backdrop::Gradient { .. }));
    let set = |path: &str, value| Op::Set {
        path: path.into(),
        value,
    };
    let words = edit.said()?.words.clone();
    let starts: Vec<f64> = words
        .sentences()
        .iter()
        .map(|sentence| sentence.start)
        .collect();
    let total = edit.length();
    if color == "black" || motion == "off" {
        scenery::clear(&mut edit.p)?;
    } else if !discs && (motion == "moving" || !colored) {
        let said: Vec<&str> = words.words.iter().map(|word| word.text.as_str()).collect();
        scenery::lay(&mut edit.p, &said, &starts, total)?;
    } else if motion == "moving" {
        scenery::follow(&mut edit.p, &starts, total, true)?;
    }
    if motion == "still" {
        scenery::hold(&mut edit.p)?;
    }
    if let Some(topic) = colors(color) {
        scenery::recolor(&mut edit.p, topic)?;
    } else if color == "black" {
        let plain = [
            set("/canvas/backdrop", json!(null)),
            set("/canvas/background", json!(Color::BLACK)),
        ];
        ops::apply_all(&mut edit.p, &plain)?;
    }
    if edit.p == was {
        return nothing("The background is like that already.");
    }
    let label = super::list::choice_label("moving_background", "color", color).to_lowercase();
    let title = match (color, motion) {
        ("keep", "off") => "Took the circles away".into(),
        ("keep", "still") => "The background stands still".into(),
        ("keep", _) => "The background moves".into(),
        _ => format!("Made the background {label}"),
    };
    Ok((title, Some("the whole video".into())))
}
