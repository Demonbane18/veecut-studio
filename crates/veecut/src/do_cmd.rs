//! `veecut do` and the MCP tools `actions` and `do`: simple edits by name or in plain words,
//! without an agent. What an action is and does lives in `veecut_engine::actions`.

use std::fmt::Write as _;

use anyhow::{Context, Result, bail};
use clap::Args;
use serde_json::{Value, json};
use veecut_engine::actions::{
    self, Action, Done, Group, InputKind, Inputs, Match, NothingToDo, Scene, Suggestion,
};
use veecut_engine::generate::Stop;
use veecut_engine::project::{Access, PROJECT_FILE, Project};
use veecut_engine::workspace::ReadOnly;

use crate::commands::{Ctx, Out, ProjectArg, project_error};

#[derive(Args, Default)]
pub struct DoArgs {
    /// What to do in your own words ("cut the pauses and add captions"), or an action with its
    /// inputs (cut_pauses pace=tight). Without it: the best next steps for this edit.
    #[arg(value_name = "REQUEST")]
    pub request: Vec<String>,
    /// Every action with its inputs.
    #[arg(long)]
    pub list: bool,
    /// Say what would change, and save nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Agree to the download a voice needs. Without it VeeCut says how big it is and stops.
    #[arg(long)]
    pub download: bool,
    /// The moment "here" means, for example 0:05.
    #[arg(long, value_name = "TIME")]
    pub at: Option<String>,
    /// Id of a selected item, as in `veecut status --json`. Repeat for more.
    #[arg(long = "item", value_name = "ID")]
    pub items: Vec<String>,
    #[command(flatten)]
    pub project: ProjectArg,
}

/// What to do: words to read, or one named action.
pub enum Ask {
    Words(String),
    Named { action: String, inputs: Inputs },
}

/// Where the person is looking, and whether to save.
#[derive(Default)]
pub struct Place {
    pub at: f64,
    pub items: Vec<String>,
    pub dry_run: bool,
    /// The person agreed to a download.
    pub download: bool,
}

impl Ctx {
    /// `veecut do`.
    pub fn do_command(&self, args: DoArgs, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        let at = match &args.at {
            None => 0.0,
            Some(text) => actions::parse_seconds(text)
                .with_context(|| format!("--at {text:?} is not a time; write 0:05 or 5"))?,
        };
        let place = Place {
            at,
            items: args.items,
            dry_run: args.dry_run,
            download: args.download,
        };
        let Some(first) = args.request.first() else {
            return self.next_steps(&args.project, &place);
        };
        let ask = if actions::find(first).is_some() {
            let mut inputs = Inputs::new();
            for pair in &args.request[1..] {
                let (id, value) = pair.split_once('=').with_context(|| {
                    format!(
                        "{pair:?} is not an input; write them as name=value, for example pace=tight"
                    )
                })?;
                inputs.insert(id.to_string(), value.to_string());
            }
            Ask::Named {
                action: first.clone(),
                inputs,
            }
        } else {
            Ask::Words(args.request.join(" "))
        };
        self.do_it(&args.project, &ask, &place, progress)
    }

    fn next_steps(&self, project: &ProjectArg, place: &Place) -> Result<Out> {
        let (project, suggestions) = self.suggestions(project, place, 6)?;
        let mut text = format!("Next for {}:", project.name);
        for next in &suggestions {
            let _ = write!(text, "\n  {:<42} {}", command(next), says(next));
        }
        text.push_str(
            "\nOr say it: veecut do \"make it 30 seconds and add music\". `veecut do --list` shows everything.",
        );
        Ok(Out::new(
            text,
            json!({ "project": project.name, "suggestions": suggestions }),
        ))
    }

    fn suggestions(
        &self,
        project: &ProjectArg,
        place: &Place,
        limit: usize,
    ) -> Result<(Project, Vec<Suggestion>)> {
        let (dir, project) = self.project(project)?;
        let file = dir.join(PROJECT_FILE);
        let scene = Scene {
            ws: &self.ws,
            project: &project,
            file: &file,
            at: place.at,
            selection: &place.items,
        };
        // Without it the counts would be guesses. A recording that cannot be read costs a number.
        let _ = actions::measure(&scene, &Stop::default());
        let next = actions::suggest(&scene, limit);
        Ok((project, next))
    }

    /// The MCP tool `actions`: suggestions first, then the rest that suits this kind of video.
    pub fn actions(&self, project: &ProjectArg) -> Result<Out> {
        let (project, next) = self.suggestions(project, &Place::default(), 6)?;
        let mut text = String::from("Suggested now, best first. Pass one to `do`:");
        for next in &next {
            let _ = write!(
                text,
                "\n{}  {}",
                json!({ "action": next.action, "inputs": next.inputs }),
                says(next)
            );
        }
        text.push_str("\n\nAll actions (id: what it does; inputs, = marks the default):");
        for action in actions::all()
            .iter()
            .filter(|a| a.kinds.is_empty() || a.kinds.contains(&project.kind))
        {
            let _ = write!(text, "\n{}", line(action));
        }
        text.push_str(
            "\n\nTimes are 0:05 or seconds. `do` also takes plain words: {\"request\": \"cut the pauses and make the captions bigger\"}.",
        );
        // The text is the whole answer; the same again as structured content would cost twice.
        Ok(Out::new(text, Value::Null))
    }

    /// Runs what was asked as one undo step.
    pub fn do_it(
        &self,
        arg: &ProjectArg,
        ask: &Ask,
        place: &Place,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Out> {
        let dir = self.ws.resolve_project(arg.project.as_deref())?;
        let loaded = self.ws.load_project(&dir).map_err(project_error)?;
        let file = dir.join(PROJECT_FILE);
        if let Access::ReadOnly { field } = loaded.access {
            return Err(project_error(ReadOnly { path: file, field }.into()));
        }
        let scene = Scene {
            ws: &self.ws,
            project: &loaded.project,
            file: &file,
            at: place.at,
            selection: &place.items,
        };
        let mut steps = match ask {
            Ask::Words(text) => {
                let steps = actions::understand(text, &scene);
                if steps.is_empty() {
                    bail!(not_understood(text, &scene));
                }
                steps
            }
            Ask::Named { action, inputs } => {
                let known = actions::find(action).with_context(|| {
                    format!("There is no action {action:?}; `veecut do --list` shows them.")
                })?;
                vec![Match {
                    action: known.id,
                    inputs: inputs.clone(),
                    text: known.name.to_string(),
                }]
            }
        };
        if place.dry_run && steps.iter().any(|step| step.action == "save_sound") {
            bail!("Saving the sound writes a file, so there is nothing to try out first.");
        }
        if place.download {
            for step in &mut steps {
                let inputs = actions::find(step.action).map_or(&[][..], |action| action.inputs);
                if inputs.iter().any(|input| input.id == "download") {
                    step.inputs.insert("download".into(), "yes".into());
                }
            }
        }
        let done = match actions::run_all(&steps, &scene, progress, &Stop::default()) {
            Ok(done) => done,
            Err(error) if error.is::<NothingToDo>() => {
                return Ok(Out::new(
                    format!("{error} Nothing changed."),
                    json!({ "changed": false, "title": error.to_string(), "actions": steps }),
                ));
            }
            Err(error) => return Err(error),
        };
        let changed = done.project != loaded.project;
        if changed && !place.dry_run {
            // Listening can take minutes, so the edit was made without the lock: an edit someone
            // else saved meanwhile is never replaced.
            self.ws
                .save_project_if(&dir, &done.project, Some(&loaded.revision))
                .map_err(project_error)?;
        }
        Ok(report(&done, &steps, changed, place.dry_run))
    }
}

fn report(done: &Done, steps: &[Match], changed: bool, dry_run: bool) -> Out {
    let mut text = done.title.clone();
    if !done.detail.is_empty() {
        let _ = write!(text, " ({})", done.detail);
    }
    text.push('.');
    for warning in &done.warnings {
        let _ = write!(text, "\n{warning}");
    }
    if dry_run {
        text.push_str("\nNothing was saved.");
    } else if changed {
        if let Some(at) = done.look_at {
            let _ = write!(text, "\nSee it at {}.", time(at));
        }
        text.push_str(" `veecut undo` takes it back.");
    }
    Out::new(
        text,
        json!({
            "changed": changed && !dry_run,
            "dry_run": dry_run,
            "title": done.title,
            "detail": done.detail,
            "warnings": done.warnings,
            "items": done.changed.iter().take(20).collect::<Vec<_>>(),
            "look_at": done.look_at.map(|t| (t * 100.0).round() / 100.0),
            "duration": (done.project.duration() * 100.0).round() / 100.0,
            "actions": steps,
        }),
    )
}

fn time(t: f64) -> String {
    let tenths = (t.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

fn not_understood(text: &str, scene: &Scene) -> String {
    let near: Vec<String> = actions::nearest(text, scene, 3)
        .iter()
        .map(|action| format!("{} ({})", action.name, action.id))
        .collect();
    let near = if near.is_empty() {
        String::new()
    } else {
        format!(" The closest it has: {}.", near.join(", "))
    };
    if crate::commands::in_agent_run() {
        format!(
            "No built-in action does exactly that, so nothing changed.{near} Do it with `ops`, or split it into simpler requests."
        )
    } else {
        format!(
            "VeeCut cannot do exactly that by itself, so nothing changed.{near} An agent can try: veecut agent {text:?}"
        )
    }
}

fn says(next: &Suggestion) -> String {
    if next.detail.is_empty() {
        next.text.clone()
    } else {
        format!("{}, {}", next.text, next.detail)
    }
}

/// The command that takes a suggestion.
fn command(next: &Suggestion) -> String {
    let mut line = format!("veecut do {}", next.action);
    for (id, value) in &next.inputs {
        let _ = if value.contains(char::is_whitespace) {
            write!(line, " {id}={value:?}")
        } else {
            write!(line, " {id}={value}")
        };
    }
    line
}

/// "cut_pauses: Removes the silences between words; pace=natural|tight"
fn line(action: &Action) -> String {
    let mut out = format!("{}: {}", action.id, action.about);
    for (i, input) in action.inputs.iter().enumerate() {
        out.push_str(if i == 0 { "; " } else { ", " });
        let kind = match &input.kind {
            InputKind::Choice { options, default } => options
                .iter()
                .map(|(id, _)| {
                    if id == default {
                        format!("={id}")
                    } else {
                        (*id).to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("|"),
            InputKind::Seconds { default, .. } => {
                default.map_or("time".into(), |t| format!("time ={t}"))
            }
            InputKind::Number { min, max, default } => format!("{min}..{max} ={default}"),
            InputKind::Text { default } => {
                default.map_or("text".into(), |t| format!("text ={t:?}"))
            }
            InputKind::File { .. } => "asset id or file".into(),
            InputKind::Color { .. } => "#RRGGBB".into(),
        };
        let _ = write!(
            out,
            "{} {kind}{}",
            input.id,
            if input.required { " (required)" } else { "" }
        );
    }
    out
}

/// `veecut do --list`. Needs no workspace.
pub fn all() -> Result<Out> {
    let mut text = String::new();
    let mut group: Option<Group> = None;
    for action in actions::all() {
        if group != Some(action.group) {
            let first = group.replace(action.group).is_none();
            let _ = write!(text, "{}{:?}", if first { "" } else { "\n" }, action.group);
        }
        let _ = write!(text, "\n  {:<17} {}", action.name, line(action));
    }
    let json: Vec<Value> = actions::all().iter().map(describe).collect();
    Ok(Out::new(text, json!({ "actions": json })))
}

fn describe(action: &Action) -> Value {
    json!({
        "id": action.id,
        "name": action.name,
        "about": action.about,
        "icon": action.icon,
        "group": action.group,
        "words": action.words,
        "kinds": action.kinds,
        "inputs": action.inputs.iter().map(|input| {
            let mut out = match &input.kind {
                InputKind::Choice { options, default } => json!({
                    "type": "choice", "default": default,
                    "options": options.iter().map(|(id, label)| json!({ "id": id, "label": label })).collect::<Vec<_>>(),
                }),
                InputKind::Seconds { min, max, default } => json!({ "type": "seconds", "min": min, "max": max, "default": default }),
                InputKind::Number { min, max, default } => json!({ "type": "number", "min": min, "max": max, "default": default }),
                InputKind::Text { default } => json!({ "type": "text", "default": default }),
                InputKind::File { what } => json!({ "type": "file", "what": what }),
                InputKind::Color { default } => json!({ "type": "color", "default": default }),
            };
            out["id"] = json!(input.id);
            out["label"] = json!(input.label);
            out["required"] = json!(input.required);
            out
        }).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::{sample_project, speech_project};

    fn args(request: &[&str]) -> DoArgs {
        DoArgs {
            request: request.iter().map(ToString::to_string).collect(),
            ..DoArgs::default()
        }
    }

    #[test]
    fn requests_and_names_make_one_step_that_undo_takes_back() {
        let Some((_temp, ctx, dir)) = sample_project() else {
            return;
        };
        let project = || Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let before = project();
        let run = |request: &[&str]| ctx.do_command(args(request), &mut |_| {});
        // Suggestions carry what `do` needs to take them.
        let next = run(&[]).unwrap();
        let first = &next.json["suggestions"][0];
        assert!(
            next.text
                .contains(&format!("veecut do {}", first["action"].as_str().unwrap()))
        );
        assert_eq!(project(), before);

        let try_out = DoArgs {
            dry_run: true,
            ..args(&["add a title \"Day 1\" and big yellow captions"])
        };
        let out = ctx.do_command(try_out, &mut |_| {}).unwrap();
        assert_eq!(out.json["changed"], false);
        assert_eq!(project(), before);

        let out = run(&["add a title \"Day 1\" and big yellow captions"]).unwrap();
        assert_eq!(out.json["actions"].as_array().unwrap().len(), 2);
        assert_ne!(project(), before);
        ctx.ws.undo(&dir).unwrap();
        assert_eq!(project().tracks, before.tracks);

        run(&["add_title", "text=Day 2", "at=0:05"]).unwrap();
        let title = |p: &Project| {
            p.tracks
                .iter()
                .flat_map(|t| &t.items)
                .any(|i| serde_json::to_string(i).unwrap().contains("Day 2") && i.start == 5.0)
        };
        assert!(title(&project()));
        // Done already is no error and no undo step.
        run(&["caption_style", "style=clean"]).unwrap();
        let saved = ctx.ws.snapshots(&dir).unwrap().len();
        let out = run(&["caption_style", "style=clean"]).unwrap();
        assert_eq!(out.json["changed"], false);
        assert_eq!(ctx.ws.snapshots(&dir).unwrap().len(), saved);
    }

    #[test]
    fn what_it_cannot_do_changes_nothing_and_names_what_it_can() {
        let (_temp, ctx, dir) = speech_project();
        let before = std::fs::read(dir.join(PROJECT_FILE)).unwrap();
        for (request, says) in [
            (
                vec!["slow down the best moment"],
                "Slow motion (slow_motion)",
            ),
            (vec!["cut_pauses", "tight"], "pace=tight"),
            (vec!["cut_pauses", "pace=warp"], "natural"),
            (vec!["add_title"], "text"),
            (vec!["cut \"hello there\""], "2 times"),
        ] {
            let error = match ctx.do_command(args(&request), &mut |_| {}) {
                Ok(out) => panic!("{request:?} did {}", out.text),
                Err(error) => format!("{error:#}"),
            };
            assert!(error.contains(says), "{request:?}: {error}");
        }
        let late = DoArgs {
            at: Some("soon".into()),
            ..args(&["cut the pauses"])
        };
        assert!(ctx.do_command(late, &mut |_| {}).is_err());
        assert_eq!(std::fs::read(dir.join(PROJECT_FILE)).unwrap(), before);
        // The moment "here" means can come from --at.
        let here = DoArgs {
            at: Some("0:06".into()),
            ..args(&["cut \"hello there\""])
        };
        ctx.do_command(here, &mut |_| {}).unwrap();
        let after = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        // The first "Hello there" plays on, up to where the second one was.
        assert!(after.main().items[0].duration > 3.5 && after.duration() < 9.0);
    }
}
