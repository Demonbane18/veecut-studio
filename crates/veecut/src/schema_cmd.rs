//! `veecut schema`: the Editor API's operations, short enough for an agent to keep in context.
//! Everything printed is read from the JSON Schema of [`Op`], so it always matches the code.

use std::fmt::Write as _;

use anyhow::{Context, Result};
use clap::Args;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};
use veecut_engine::ops::Op;

use crate::commands::Out;
use crate::list_cmd::{Names, names};

const INTRO: &str = r#"Editor API operations. Send one, or an array applied together: [{"op":"cut_range","from":2,"to":3.5}]
`?` marks an optional field. `=` gives its default, left out when it is null, 0 or false.
Times are timeline seconds; in an array, all of them mean the edit before the array.
Positions and sizes are fractions of the canvas.
"#;

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct SchemaArgs {
    /// One operation, for example add_clip, for its full JSON schema. Omit to list them all.
    pub op: Option<String>,
    /// Instead of the operations, the names of one kind with a line about each.
    // On the command line this is `veecut list`.
    #[arg(skip)]
    pub names: Option<Names>,
}

/// Every operation and type on one line each, or one operation's JSON schema. The JSON result is
/// the full schema, or the same operation.
pub fn schema(args: SchemaArgs) -> Result<Out> {
    if let Some(what) = args.names {
        return names(what);
    }
    // `Out` writes f32 defaults as short decimals, so the text is made from its JSON.
    let mut out = Out::new("", serde_json::to_value(schemars::schema_for!(Op))?);
    match args.op {
        None => out.text = list(&out.json),
        Some(name) => {
            out.json = one(&out.json, name.trim())?;
            out.text = out.json.to_string();
        }
    }
    Ok(out)
}

fn list(schema: &Value) -> String {
    let mut text = String::from(INTRO);
    for op in items(schema, "oneOf") {
        let meaning = meaning(op["description"].as_str().unwrap_or_default());
        let _ = writeln!(text, "{} {meaning}", type_of(op));
    }
    text.push_str("\nTypes. A patch takes the fields of the item's own type:\n");
    for (name, node) in schema["$defs"].as_object().into_iter().flatten() {
        let _ = write!(text, "{name} = {}", type_of(node));
        // A pattern is for validators; its description is for readers.
        if let (Some(_), Some(words)) = (node["pattern"].as_str(), node["description"].as_str()) {
            let _ = write!(text, " ({words})");
        }
        text.push('\n');
    }
    text
}

/// One operation with only the definitions it reaches.
fn one(schema: &Value, name: &str) -> Result<Value> {
    let named = |op: &&Value| op["properties"]["op"]["const"] == name;
    let mut op = items(schema, "oneOf")
        .iter()
        .find(named)
        .cloned()
        .with_context(|| {
            let names: Vec<_> = items(schema, "oneOf")
                .iter()
                .filter_map(|op| op["properties"]["op"]["const"].as_str())
                .collect();
            format!("unknown op {name:?}; use one of: {}", names.join(", "))
        })?;
    let mut wanted = Vec::new();
    references(&op, &mut wanted);
    let mut defs = Map::new();
    while let Some(name) = wanted.pop() {
        if !defs.contains_key(&name) {
            let node = schema["$defs"][&name].clone();
            references(&node, &mut wanted);
            defs.insert(name, node);
        }
    }
    if !defs.is_empty() {
        op["$defs"] = Value::Object(defs);
    }
    Ok(op)
}

/// Adds the name in every `$ref` under `node`.
fn references(node: &Value, names: &mut Vec<String>) {
    match node {
        Value::Object(fields) => {
            names.extend(reference(node).map(str::to_owned));
            fields.values().for_each(|value| references(value, names));
        }
        Value::Array(values) => values.iter().for_each(|value| references(value, names)),
        _ => {}
    }
}

fn reference(node: &Value) -> Option<&str> {
    node["$ref"].as_str()?.strip_prefix("#/$defs/")
}

fn items<'a>(node: &'a Value, key: &str) -> &'a [Value] {
    node[key].as_array().map_or(&[], Vec::as_slice)
}

/// A schema in TypeScript's notation: `number`, `Zoom[]`, `cover | contain`,
/// `{x: number, y: number}`.
fn type_of(node: &Value) -> String {
    let mut parts = Vec::new();
    if node["properties"].is_object() {
        parts.push(format!("{{{}}}", fields(node)));
    }
    parts.extend(reference(node).map(str::to_owned));
    let choices: Vec<_> = items(node, "oneOf")
        .iter()
        .chain(items(node, "anyOf"))
        .filter(|choice| choice["type"] != "null")
        .map(type_of)
        .collect();
    if !choices.is_empty() {
        let choices = choices.join(" | ");
        parts.push(if parts.is_empty() {
            choices
        } else {
            format!("({choices})")
        });
    }
    if !parts.is_empty() {
        return parts.join(" & ");
    }
    if let Some(value) = node["const"].as_str() {
        return value.to_owned();
    }
    let values: Vec<_> = items(node, "enum")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if !values.is_empty() {
        return values.join(" | ");
    }
    // A nullable type belongs to an optional field, which `?` already marks.
    let kind = node["type"].as_str().or_else(|| {
        items(node, "type")
            .iter()
            .filter_map(Value::as_str)
            .find(|kind| *kind != "null")
    });
    match kind {
        Some("array") => format!("{}[]", type_of(&node["items"])),
        Some(kind) => kind.to_owned(),
        None => "any".to_owned(),
    }
}

/// An object's fields, required ones first.
fn fields(node: &Value) -> String {
    let required: Vec<_> = items(node, "required")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let optional = node["properties"]
        .as_object()
        .into_iter()
        .flat_map(Map::keys)
        .map(String::as_str)
        .filter(|name| !required.contains(name));
    let mut text = String::new();
    for name in required.iter().copied().chain(optional) {
        let field = &node["properties"][name];
        if !text.is_empty() {
            text.push_str(", ");
        }
        let mark = if required.contains(&name) { "" } else { "?" };
        let _ = write!(text, "{name}{mark}: {}", type_of(field));
        match &field["default"] {
            Value::Null | Value::Bool(false) => {}
            Value::Number(number) if number.as_f64() == Some(0.0) => {}
            Value::String(word) => {
                let _ = write!(text, " = {word}");
            }
            value => {
                let _ = write!(text, " = {value}");
            }
        }
    }
    text
}

/// The first sentences of a doc comment, as many as fit one short line.
fn meaning(description: &str) -> String {
    let text = description.replace('\n', " ");
    let mut end = 0;
    for sentence in text.split_inclusive(". ") {
        if end > 0 && end + sentence.len() > 170 {
            break;
        }
        end += sentence.len();
    }
    text[..end].trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(op: Option<&str>) -> String {
        let op = op.map(str::to_owned);
        schema(SchemaArgs { op, names: None }).unwrap().text
    }

    #[test]
    fn the_list_names_every_op_field_and_type_in_one_short_page() {
        let list = text(None);
        assert!(list.len() < 8_000, "{} bytes", list.len());
        let full = serde_json::to_value(schemars::schema_for!(Op)).unwrap();
        for op in items(&full, "oneOf") {
            let name = op["properties"]["op"]["const"].as_str().unwrap();
            let line = list
                .lines()
                .find(|line| line.starts_with(&format!("{{op: {name}, ")))
                .unwrap_or_else(|| panic!("{name} is missing from:\n{list}"));
            for (field, _) in op["properties"].as_object().unwrap() {
                let required = items(op, "required").contains(&Value::from(field.as_str()));
                let shown = format!("{field}{}: ", if required { "" } else { "?" });
                assert!(line.contains(&shown), "{shown:?} is missing from {line}");
            }
        }
        for name in full["$defs"].as_object().unwrap().keys() {
            assert!(list.contains(&format!("\n{name} = ")), "{name}");
        }
        // Spelled out for each kind of schema node: a default, a nullable reference, an array, a
        // tagged union, an enum and a free-form value.
        for shown in [
            "{op: add_zoom, at: number, duration: number, ease?: number, focus?: Point, scale?: number = 1.12} Zoom",
            "zooms?: Zoom[]",
            "motion?: Motion} & ({type: clip} & Clip | {type: text} & Text | ",
            "\nFit = cover | contain\n",
            "\nColor = string (sRGB color, #RRGGBB or #RRGGBBAA)\n",
            "{op: set, path: string, value: any} Set any project value by JSON pointer",
        ] {
            assert!(list.contains(shown), "{shown:?} is missing from:\n{list}");
        }
    }

    #[test]
    fn one_op_is_complete_json_with_only_the_definitions_it_uses() {
        let cut: Value = serde_json::from_str(&text(Some("cut_range"))).unwrap();
        assert_eq!(cut["required"], serde_json::json!(["op", "from", "to"]));
        assert!(cut.get("$defs").is_none(), "{cut}");
        let clip: Value = serde_json::from_str(&text(Some(" add_clip "))).unwrap();
        let used: Vec<_> = clip["$defs"].as_object().unwrap().keys().collect();
        assert_eq!(used, ["Place"]);
        // Every reference resolves inside the answer, however deep.
        let item: Value = serde_json::from_str(&text(Some("add_item"))).unwrap();
        let mut names = Vec::new();
        references(&item, &mut names);
        assert!(names.contains(&"TransitionKind".to_owned()), "{names:?}");
        for name in names {
            assert!(item["$defs"][&name].is_object(), "{name}");
        }
        let error = schema(SchemaArgs {
            op: Some("cut".into()),
            names: None,
        })
        .err()
        .unwrap()
        .to_string();
        assert!(
            error.contains("\"cut\"") && error.contains("cut_range, split"),
            "{error}"
        );
    }
}
