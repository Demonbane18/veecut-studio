//! Input values as text: checked against an action's inputs, then read by type.

use anyhow::{Context, Result, bail};

use super::understand::parse_color;
use super::{Action, FileKind, Input, InputKind, Inputs};
use crate::project::{AssetKind, AssetRole, Color, Project};

/// The checked inputs of one run.
pub(super) struct Values<'a> {
    action: &'static Action,
    given: &'a Inputs,
}

/// Refuses ids the action does not have, bad values and missing required inputs, naming the
/// valid ones.
pub fn check(action: &Action, inputs: &Inputs) -> Result<()> {
    for (id, value) in inputs {
        let Some(input) = action.inputs.iter().find(|input| input.id == id) else {
            bail!(unknown(action, id));
        };
        check_value(input, value)?;
    }
    for input in action.inputs.iter().filter(|input| input.required) {
        if inputs
            .get(input.id)
            .is_none_or(|value| value.trim().is_empty())
        {
            bail!(
                "{} needs {}: give {}.",
                action.name,
                input.label.to_lowercase(),
                example(input)
            );
        }
    }
    Ok(())
}

/// Why `action` does not take an input called `id`, and what it does take.
pub(super) fn unknown(action: &Action, id: &str) -> String {
    let ids: Vec<&str> = action.inputs.iter().map(|input| input.id).collect();
    match ids.as_slice() {
        [] => format!("{} takes no inputs, so {id:?} does not fit.", action.name),
        ids => format!(
            "{} has no input {id:?}. It takes: {}.",
            action.name,
            ids.join(", ")
        ),
    }
}

fn example(input: &Input) -> String {
    match input.kind {
        InputKind::Choice { options, .. } => format!(
            "{}={}",
            input.id,
            options
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>()
                .join("|")
        ),
        InputKind::File { .. } => format!("{}=FILE", input.id),
        InputKind::Seconds { .. } => format!("{}=0:05", input.id),
        InputKind::Number { default, .. } => format!("{}={default}", input.id),
        InputKind::Color { .. } => format!("{}=#FFD400", input.id),
        InputKind::Text { .. } => format!("{}=\"…\"", input.id),
    }
}

fn check_value(input: &Input, value: &str) -> Result<()> {
    let ranged = |number: Option<f64>, min: f64, max: f64, unit: &str| -> Result<()> {
        match number {
            Some(n) if (min..=max).contains(&n) => Ok(()),
            _ => bail!(
                "{} must be from {min} to {max}{unit}, not {value:?}.",
                input.label
            ),
        }
    };
    match input.kind {
        InputKind::Choice { options, .. } => {
            if !options.iter().any(|(id, _)| *id == value) {
                bail!(
                    "{} can be {}, not {value:?}.",
                    input.label,
                    options
                        .iter()
                        .map(|(id, _)| *id)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            Ok(())
        }
        InputKind::Seconds { min, max, .. } => ranged(parse_seconds(value), min, max, " seconds"),
        InputKind::Number { min, max, .. } => ranged(value.trim().parse().ok(), min, max, ""),
        InputKind::Color { .. } => parse_color(value).map(drop),
        InputKind::Text { .. } | InputKind::File { .. } => Ok(()),
    }
}

/// "5", "5s", "5.5 s", "0:05", "1:02:03". None for anything else.
pub fn parse_seconds(text: &str) -> Option<f64> {
    let text = text.trim().trim_end_matches('s').trim_end();
    let mut total = 0.0;
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    for (i, part) in parts.iter().enumerate() {
        let digits = part.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        let n: f64 = part.parse().ok().filter(|_| digits)?;
        if i > 0 && n >= 60.0 {
            return None;
        }
        total = total * 60.0 + n;
    }
    Some(total)
}

impl<'a> Values<'a> {
    pub fn new(action: &'static Action, given: &'a Inputs) -> Result<Self> {
        check(action, given)?;
        Ok(Values { action, given })
    }

    fn input(&self, id: &str) -> &'static Input {
        self.action
            .inputs
            .iter()
            .find(|input| input.id == id)
            .unwrap_or_else(|| panic!("{} has no input {id}", self.action.id))
    }

    /// The value the caller gave, not a default.
    pub fn given(&self, id: &str) -> Option<&'a str> {
        self.given
            .get(id)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    }

    pub fn choice(&self, id: &str) -> &'a str {
        match (self.given(id), &self.input(id).kind) {
            (Some(value), _) => value,
            (None, InputKind::Choice { default, .. }) => default,
            _ => unreachable!("{id} is not a choice"),
        }
    }

    pub fn number(&self, id: &str) -> f64 {
        match (self.given(id), &self.input(id).kind) {
            (Some(value), _) => value.parse().expect("checked"),
            (None, InputKind::Number { default, .. }) => *default,
            _ => unreachable!("{id} is not a number"),
        }
    }

    pub fn seconds(&self, id: &str) -> Option<f64> {
        match (self.given(id), &self.input(id).kind) {
            (Some(value), _) => parse_seconds(value),
            (None, InputKind::Seconds { default, .. }) => *default,
            _ => unreachable!("{id} is not a time"),
        }
    }

    pub fn text(&self, id: &str) -> Option<String> {
        match (self.given(id), &self.input(id).kind) {
            (Some(value), _) => Some(value.to_string()),
            (None, InputKind::Text { default }) => default.map(str::to_string),
            _ => unreachable!("{id} is not text"),
        }
    }

    pub fn color(&self, id: &str) -> Option<Color> {
        match (self.given(id), &self.input(id).kind) {
            (Some(value), _) => parse_color(value).ok(),
            (None, InputKind::Color { default }) => *default,
            _ => unreachable!("{id} is not a colour"),
        }
    }
}

impl super::Edit<'_> {
    /// The project's asset that input `id` names: an asset id, the name of a file already in the
    /// project, or a file to bring in as `role`. None when the input was left out.
    pub(super) fn file(&mut self, id: &str, role: AssetRole) -> Result<Option<String>> {
        let Some(name) = self.values.given(id) else {
            return Ok(None);
        };
        let InputKind::File { what } = self.values.input(id).kind else {
            unreachable!("{id} is not a file");
        };
        let asset = match in_project(&self.p, name) {
            Some(asset) => asset.to_string(),
            None => {
                let path = [
                    std::path::PathBuf::from(name),
                    self.scene.ws.inbox().join(name),
                    self.scene.ws.root.join(name),
                    self.scene.ws.footage().join(name),
                    self.scene.ws.root.join("my-sounds/music").join(name),
                ]
                .into_iter()
                .find(|path| path.is_file())
                .with_context(|| {
                    format!("{name} was not found. Add it to your media, or give its full path.")
                })?;
                self.scene.ws.check_agent_file(&path)?;
                let dir = self.scene.dir();
                let real = std::fs::canonicalize(&path).ok();
                let known = self.p.assets.iter().find(|asset| {
                    real.is_some()
                        && std::fs::canonicalize(self.p.asset_path(dir, asset)).ok() == real
                });
                match known {
                    Some(asset) => asset.id.clone(),
                    None => {
                        let id = self.scene.ws.add_asset(&mut self.p, dir, &path, role)?;
                        // Asked for a picture, people also give a video.
                        let new = self.p.assets.iter_mut().find(|asset| asset.id == id);
                        if let Some(new) = new.filter(|new| new.kind == AssetKind::Video)
                            && role == AssetRole::Image
                        {
                            new.role = AssetRole::Broll;
                        }
                        id
                    }
                }
            }
        };
        let kind = self.p.asset(&asset).context("the file vanished")?.kind;
        let fits = match what {
            FileKind::Picture => kind == AssetKind::Image,
            FileKind::Video => kind == AssetKind::Video,
            FileKind::Audio => kind == AssetKind::Audio,
            FileKind::Any => kind != AssetKind::Audio,
        };
        if !fits {
            bail!(
                "{name} is not {}.",
                match what {
                    FileKind::Picture => "a picture",
                    FileKind::Video => "a video",
                    FileKind::Audio => "a sound file",
                    FileKind::Any => "a picture or a video",
                }
            );
        }
        Ok(Some(asset))
    }
}

/// The asset with this id, or the only one whose file has this name, with or without its extension.
pub(super) fn in_project<'p>(p: &'p Project, name: &str) -> Option<&'p str> {
    if let Some(asset) = p.asset(name) {
        return Some(&asset.id);
    }
    let mut named = p.assets.iter().filter(|asset| {
        [asset.path.file_name(), asset.path.file_stem()]
            .into_iter()
            .flatten()
            .any(|part| part.to_string_lossy().eq_ignore_ascii_case(name))
    });
    match (named.next(), named.next()) {
        (Some(asset), None) => Some(&asset.id),
        _ => None,
    }
}
