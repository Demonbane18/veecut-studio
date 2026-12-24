//! What can be set about the thing that is selected, or about the project when nothing is. One
//! file has the form of one kind of thing, `fields.rs` the rows they are made of.
//!
//! A form gets the value it edits and returns true when the person changed it. [`show`] turns
//! the difference into one op.

use std::{
    cell::RefCell,
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

use eframe::egui::{self, DragValue, Id, Response, TextEdit, Ui, emath::Numeric};
use serde_json::{Map, Value, json};
use veecut_engine::{
    graphics::{CaptionPlacement, FaceFit, Graphics, Slot, clear_frame},
    ops::Op,
    project::*,
    render::math::pose_at,
    style::{Placement, Spot},
};

use crate::{
    app::{AUTO_REVIEW_AT, AUTO_REVIEW_PREFIX, AUTO_SUMMARY_PREFIX},
    icons::Icon,
    kit::{self, Unit},
    theme::{self, WARN, content_color},
};

mod camera;
mod caption;
mod clip;
mod effects;
mod fields;
mod motion;
mod project;
mod review;
mod shape;
mod sound;
mod text;

pub(crate) use caption::captions;
pub(crate) use effects::usual_effect;
use fields::*;
pub(crate) use fields::{finish_frame, take_draft};
pub(crate) use project::adjust;
#[cfg(test)]
pub(crate) use review::summary;
pub(crate) use review::{needs_review, pending_reviews, receipt};
pub(crate) use sound::mix;
pub(crate) use text::{edit_words, text_position};

/// The selected item, or the project when nothing is selected.
pub(crate) fn show(
    ui: &mut Ui,
    project: &Project,
    selected: Option<&str>,
    dir: &Path,
    playhead: f64,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector", |ui| {
        let found = selected
            .and_then(|id| project.find(id))
            .map(|(t, i)| (&project.tracks[t], &project.tracks[t].items[i]));
        match found {
            Some((track, item)) => {
                ui.push_id(item.id.as_str(), |ui| {
                    ops.extend(item_form(
                        ui, project, track, item, dir, playhead, thumbnail,
                    ));
                });
            }
            None => project::form(ui, project, &mut ops),
        }
    });
    finish_form(ui, ops)
}

fn item_form(
    ui: &mut Ui,
    project: &Project,
    track: &Track,
    item: &Item,
    dir: &Path,
    playhead: f64,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> Option<Op> {
    let name = match &item.body {
        ItemBody::Clip(c) => asset_name(project, &c.asset).unwrap_or("Missing file".into()),
        ItemBody::Text(_) => "Text".into(),
        ItemBody::Caption(_) => "Caption".into(),
        ItemBody::Shape(_) => "Shape".into(),
        ItemBody::Adjust(_) => "Effect".into(),
    };
    let heading = ui.add(egui::Label::new(egui::RichText::new(name.as_ref()).heading()).truncate());
    heading.on_hover_ui(|ui| {
        ui.label(name.as_ref());
        ui.weak(&item.id);
    });
    ui.small(
        egui::RichText::new(format!(
            "{} to {}",
            crate::timeline::fine_clock(item.start),
            crate::timeline::fine_clock(item.end())
        ))
        .color(theme::TEXT_MUTED),
    );
    ui.add_space(4.0);
    let height = project.canvas.height as f32;
    let mut edited = item.clone();
    let mut changed = match &mut edited.body {
        ItemBody::Clip(clip) => clip::form(ui, project, track, item, clip, thumbnail),
        ItemBody::Text(text) => text::form(ui, project, dir, &item.id, text),
        ItemBody::Caption(caption) => caption::form(ui, item.duration, caption),
        ItemBody::Shape(shape) => shape::form(ui, shape, height),
        ItemBody::Adjust(_) => false,
    };
    let adjust = matches!(item.body, ItemBody::Adjust(_));
    let mega = matches!(&item.body, ItemBody::Text(text) if text.preset == TextPreset::Mega);
    let overlay = track.kind == TrackKind::Overlay;
    if overlay || track.kind == TrackKind::Text {
        let fps = project.canvas.fps;
        changed |= motion::form(ui, item, &mut edited.motion, playhead, fps, adjust);
    }
    if overlay && !mega {
        changed |= effects::form(ui, &mut edited.effects);
        if !adjust {
            changed |= effects::blend(ui, &mut edited.blend);
        }
    }
    if changed {
        patch_op(item, &edited)
    } else {
        None
    }
}

fn asset_name<'a>(project: &'a Project, id: &str) -> Option<std::borrow::Cow<'a, str>> {
    project
        .asset(id)?
        .path
        .file_name()
        .map(|name| name.to_string_lossy())
}

/// Asks the player to play from `at`.
pub(crate) fn request_play(ctx: &egui::Context, at: f64) {
    ctx.data_mut(|data| data.insert_temp(Id::unique("play-this-part"), at));
}

pub(crate) fn take_play(ctx: &egui::Context) -> Option<f64> {
    ctx.data_mut(|data| data.remove_temp(Id::unique("play-this-part")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::ops;

    fn text_item() -> Item {
        Item::new(
            "t1",
            0.0,
            2.0,
            ItemBody::Text(Text {
                text: "Hi".into(),
                preset: TextPreset::Card,
                style: TextStyle {
                    color: Some(Color::YELLOW),
                    size: Some(0.1),
                    ..Default::default()
                },
                position: Some(Point::CENTER),
                anim_in: Anim::Fade,
                anim_out: Anim::None,
                ..Default::default()
            }),
        )
    }

    #[test]
    fn patch_removes_cleared_optionals_and_overrides() {
        let old = text_item();
        let mut p = Project::new("t", VideoKind::default(), Canvas::vertical());
        p.tracks[2].items.push(old.clone());

        let mut new = old.clone();
        let ItemBody::Text(t) = &mut new.body else {
            unreachable!()
        };
        t.text = "Yo".into();
        t.style.color = None;
        t.position = None;
        ops::apply(&mut p, &patch_op(&old, &new).unwrap()).unwrap();
        assert_eq!(p.tracks[2].items[0], new);

        // Clearing the last override drops the whole style key.
        let before = new.clone();
        let ItemBody::Text(t) = &mut new.body else {
            unreachable!()
        };
        t.style = TextStyle::default();
        ops::apply(&mut p, &patch_op(&before, &new).unwrap()).unwrap();
        assert_eq!(p.tracks[2].items[0], new);
        assert!(patch_op(&new, &new).is_none());
    }

    #[test]
    fn shape_patch_switches_fill_kind_and_clears_optional_fields() {
        let old = Item::new(
            "shape",
            0.0,
            2.0,
            ItemBody::Shape(Shape {
                kind: ShapeKind::Rect,
                frame: None,
                fill: Some(Fill::Color(Color::WHITE)),
                stroke: Some(Stroke {
                    color: Color::BLACK,
                    width: 0.01,
                }),
                radius: 0.0,
                anim: None,
            }),
        );
        let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
        let track = project
            .tracks
            .iter_mut()
            .find(|track| track.kind == TrackKind::Overlay)
            .unwrap();
        track.items.push(old.clone());
        let mut edited = old.clone();
        let ItemBody::Shape(shape) = &mut edited.body else {
            unreachable!()
        };
        shape.fill = Some(Fill::Gradient {
            from: Color::WHITE,
            to: Color::BLACK,
            angle: 45.0,
            radial: false,
        });
        shape.stroke = None;
        shape.radius = 0.15;
        ops::apply(&mut project, &patch_op(&old, &edited).unwrap()).unwrap();
        let (track, item) = project.find(&edited.id).unwrap();
        assert_eq!(project.tracks[track].items[item], edited);
    }
}
