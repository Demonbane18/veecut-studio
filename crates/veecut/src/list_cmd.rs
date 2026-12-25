//! `veecut list`: the names an edit can use with one line about each, so nobody has to guess one.
//! What a name means is read from the JSON Schema, which takes it from the code.

use std::fmt::Write as _;

use anyhow::Result;
use clap::{Args, ValueEnum};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use veecut_engine::project::{
    Anim, FilterLook, Fx, LoopAnim, ParamField, ParamValue, ShapeKind, TransitionKind,
};

use crate::commands::{Out, fonts};

#[derive(Clone, Copy, Debug, ValueEnum, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Names {
    Transitions,
    Effects,
    Filters,
    Animations,
    Shapes,
    Stickers,
    Fonts,
}

#[derive(Args)]
pub struct ListArgs {
    /// Which names to list.
    #[arg(value_enum)]
    what: Names,
}

pub fn list(args: ListArgs) -> Result<Out> {
    names(args.what)
}

/// One line for each name of a kind, in the order of the editor's menus.
pub fn names(what: Names) -> Result<Out> {
    Ok(match what {
        Names::Transitions => out(
            "Transitions. {\"op\":\"patch\",\"item\":\"clip-2\",\"patch\":{\"transition\":{\"kind\":NAME,\"duration\":SECONDS}}}",
            rows(TransitionKind::ALL, |kind| {
                // Some are counted in frames; most edits have 30 a second.
                json!({ "seconds": (kind.usual_length(30.0) * 1000.0).round() / 1000.0 })
            })?,
        ),
        Names::Effects => out(
            "Effects. {\"fx\":NAME,\"amount\":0..1} in an item's effects, up to eight. Sizes are fractions of the canvas height.",
            rows(Fx::ALL, |fx| json!({ "settings": settings(*fx) }))?,
        ),
        Names::Filters => out(
            "Filters. {\"look\":NAME,\"amount\":0..1} as a clip's filter, or as /look/filter for the whole video.",
            rows(FilterLook::ALL, |_| json!({}))?,
        ),
        Names::Animations => {
            let mut all = rows(Anim::ALL, |_| json!({ "use": "in and out" }))?;
            all.extend(rows(LoopAnim::ALL, |_| json!({ "use": "repeat" }))?);
            out(
                "Animations. In and out: a text's anim_in and anim_out, or enter and exit of a clip's anim. Repeat: a text's anim_loop, or repeat of a clip's anim.",
                all,
            )
        }
        Names::Shapes => out(
            "Shapes. The kind of an add_item with \"type\":\"shape\".",
            rows(ShapeKind::ALL, |_| json!({}))?,
        ),
        Names::Stickers => crate::sticker_cmd::list(None)?,
        Names::Fonts => fonts()?,
    })
}

/// Every variant's name in a project file, what it does, and what `more` adds.
fn rows<T: Serialize + JsonSchema>(all: &[T], more: impl Fn(&T) -> Value) -> Result<Vec<Value>> {
    let schema = serde_json::to_value(schemars::schema_for!(T))?;
    let variants = schema["oneOf"].as_array().cloned().unwrap_or_default();
    all.iter()
        .map(|variant| {
            let mut row = more(variant);
            let name = serde_json::to_value(variant)?;
            let about = variants.iter().find(|v| v["const"] == name);
            let about = about.and_then(|v| v["description"].as_str());
            row["about"] = json!(about.unwrap_or_default().replace('\n', " "));
            row["name"] = name;
            Ok(row)
        })
        .collect()
}

fn out(heading: &str, rows: Vec<Value>) -> Out {
    let mut text = format!("{heading}\n");
    for row in &rows {
        let field = |key: &str| row[key].as_str().unwrap_or_default();
        let _ = write!(text, "  {:<12} {}", field("name"), field("about"));
        if let Some(seconds) = row["seconds"].as_f64() {
            let _ = write!(text, " Usually {seconds} s.");
        }
        if !field("settings").is_empty() {
            let _ = write!(text, " Settings: {}.", field("settings"));
        }
        if !field("use").is_empty() {
            let _ = write!(text, " [{}]", field("use"));
        }
        text.push('\n');
    }
    Out::new(text, json!({ "names": rows }))
}

/// "size up to 0.3 (0.08), color": the fields besides `amount`, with their defaults.
fn settings(fx: Fx) -> String {
    let settings = fx.params().iter().filter_map(|param| {
        let name = match param.field {
            ParamField::Amount => return None,
            ParamField::Size => "size",
            ParamField::Speed => "speed",
            ParamField::Color => return Some("color".to_owned()),
            ParamField::Seed => return Some("seed".to_owned()),
        };
        let most = param.range.map_or(0.0, |(_, most)| most);
        Some(match param.default {
            ParamValue::Number(usual) if usual > 0.0 => format!("{name} up to {most} ({usual})"),
            _ => format!("{name} up to {most}"),
        })
    });
    settings.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_in_a_list_is_one_a_project_takes_and_says_what_it_does() {
        for what in [
            Names::Transitions,
            Names::Effects,
            Names::Filters,
            Names::Animations,
            Names::Shapes,
        ] {
            let out = names(what).unwrap();
            let rows = out.json["names"].as_array().unwrap();
            assert_eq!(out.text.lines().count(), rows.len() + 1, "{}", out.text);
            for row in rows {
                assert!(row["name"].is_string(), "{what:?}: {row}");
                assert!(
                    row["about"].as_str().unwrap().ends_with('.'),
                    "{what:?}: {row}"
                );
            }
        }
        let row = |what, name: &str| -> Value {
            let out = names(what).unwrap();
            let rows = out.json["names"].as_array().unwrap();
            rows.iter().find(|row| row["name"] == name).unwrap().clone()
        };
        let slide = row(Names::Transitions, "slide_left");
        let transition = json!({ "kind": slide["name"], "duration": slide["seconds"] });
        serde_json::from_value::<veecut_engine::project::Transition>(transition).unwrap();
        assert_eq!(
            row(Names::Effects, "zoom_blur")["settings"],
            "size up to 0.3 (0.08)"
        );
    }
}
