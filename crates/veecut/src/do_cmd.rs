//! `veecut do` and the MCP tools `actions` and `do`: simple edits by name or in plain words,
//! without an agent. What an action is and does lives in `veecut_engine::actions`.

use std::fmt::Write as _;

use anyhow::{Context, Result, bail};
use clap::Args;
use serde_json::{Value, json};
use veecut_engine::actions::{
    self, Action, Done, Group, InputKind, Inputs, Match, NothingToDo, Paid, Scene, Suggestion,
};
use veecut_engine::generate::Stop;
use veecut_engine::project::{Access, PROJECT_FILE, Project};
use veecut_engine::recipes::quoted;
use veecut_engine::speak::size;
use veecut_engine::workspace::ReadOnly;

use crate::commands::{Ctx, Out, ProjectArg, project_error};

#[derive(Args, Default)]
pub struct DoArgs {
    /// What to do in your own words ("cut the pauses and add captions") or an action
    /// (cut_pauses), either with inputs (pace=tight). Without it: the best next steps for this edit.
    #[arg(value_name = "REQUEST")]
    pub request: Vec<String>,
    /// Every action with its inputs.
    #[arg(long)]
    pub list: bool,
    /// Say what would change, and save nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Agree to the download a voice needs, or that --dry-run needs to try something out. Without
    /// it VeeCut says how big it is and stops.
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

/// What to do.
#[derive(Default)]
pub struct Ask {
    /// Words to read, or the id of an action.
    pub words: String,
    /// What was given beside them as `name=value`.
    pub inputs: Inputs,
}

impl Ask {
    /// Takes every `name=value` out of what was typed, as one argument or as several.
    pub fn read(typed: &[String]) -> Ask {
        let mut ask = Ask::default();
        let mut words = Vec::new();
        for argument in typed {
            let argument = argument.replace(['“', '”'], "\"");
            // The shell hands over text="Day 2" as one argument, `text=Day 2`: the value goes on
            // up to the next input there is.
            let whole = pair(&argument).is_some();
            let mut last: Option<(&str, usize)> = None;
            let mut give = |id: &str, value: &str| {
                ask.inputs.insert(id.into(), unquoted(value.trim()).into());
            };
            let (mut end, mut quote, mut before) = (0, None, ' ');
            for token in argument.split_inclusive(|c: char| {
                match quote {
                    Some(open) if open == c => quote = None,
                    // Elsewhere it is an apostrophe.
                    None if c == '"' || c == '\'' && before == '=' => quote = Some(c),
                    _ => {}
                }
                before = c;
                c.is_whitespace() && quote.is_none()
            }) {
                let start = end;
                end += token.len();
                match pair(token) {
                    Some((id, value)) if !whole => give(id, value),
                    Some((id, _)) if start == 0 || is_input(id) => {
                        if let Some((id, from)) = last.replace((id, start + id.len() + 1)) {
                            give(id, &argument[from..start]);
                        }
                    }
                    _ if whole => {}
                    _ => words.push(token.trim().to_string()),
                }
            }
            if let Some((id, from)) = last {
                give(id, &argument[from..]);
            }
        }
        words.retain(|word| !word.is_empty());
        ask.words = words.join(" ");
        ask
    }
}

/// `value` without the quotes around it.
fn unquoted(value: &str) -> &str {
    let inside = |quote: char| value.strip_prefix(quote)?.strip_suffix(quote);
    inside('"').or_else(|| inside('\'')).unwrap_or(value)
}

/// "from" and "16" of "from=16".
fn pair(token: &str) -> Option<(&str, &str)> {
    let (id, value) = token.split_once('=')?;
    let named = id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    named.then_some((id, value))
}

/// Whether any action has an input called `id`.
fn is_input(id: &str) -> bool {
    let mut inputs = actions::all().iter().flat_map(|action| action.inputs);
    inputs.any(|input| input.id == id)
}

/// Where the person is looking, and whether to save.
#[derive(Default)]
pub struct Place {
    pub at: f64,
    pub items: Vec<String>,
    pub dry_run: bool,
    /// The person agreed to a download.
    pub download: bool,
    /// Asked over MCP, so an answer names the tool and not the command.
    pub mcp: bool,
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
            mcp: false,
        };
        if args.request.is_empty() {
            return self.next_steps(&args.project, &place);
        }
        self.do_it(&args.project, &Ask::read(&args.request), &place, progress)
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
        let mut steps = match actions::find(&ask.words) {
            Some(action) => vec![Match {
                action: action.id,
                inputs: ask.inputs.clone(),
                text: action.name.to_string(),
            }],
            None if ask.words.is_empty() => bail!(
                "Say what to do as well, for example: veecut do \"blur the background\" from=0:05 to=0:10"
            ),
            None => {
                if let Some(paid) = actions::paid(&ask.words, &scene) {
                    bail!(costs_credits(&paid, place.mcp));
                }
                actions::understand_with(&ask.words, &ask.inputs, &scene)?
            }
        };
        if steps.is_empty() {
            // "cut_pauses tight"
            if let Some((action, more)) = ask.words.split_once(' ')
                && action.contains('_')
                && actions::find(action).is_some()
            {
                bail!("{more:?} is not an input; write them as name=value, for example pace=tight");
            }
            bail!(not_understood(&ask.words, &scene, place.mcp));
        }
        // The app opens a title without words for typing. Here nobody could.
        let empty = |step: &Match| step.action == "add_title" && !step.inputs.contains_key("text");
        if steps.iter().any(empty) && actions::title_line(&scene).is_none() {
            bail!("Say what the title says, for example: add a title \"Day 1\"");
        }
        if place.dry_run && steps.iter().any(|step| step.action == "save_sound") {
            bail!("Saving the sound writes a file, so there is nothing to try out first.");
        }
        if place.dry_run && steps.iter().any(|step| step.action == "find_pictures") {
            bail!(
                "Finding pictures asks free picture sites and downloads what fits, so there is nothing to try out first. Undo takes them away again."
            );
        }
        if place.dry_run && !place.download {
            let first = actions::download_first(&steps, &scene);
            if !first.is_empty() {
                let first = first.iter().map(|need| {
                    let size = size(need.bytes);
                    format!("{}, a download of about {size}", need.model)
                });
                bail!(
                    "Trying this out first needs {}. If that is fine, run it again with --download (download=true over MCP).",
                    first.collect::<Vec<_>>().join(", and ")
                );
            }
        }
        if place.download {
            actions::agree(&mut steps);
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
            done.keep_words(&dir)?;
        }
        let mut out = report(&done, &steps, changed, place.dry_run);
        if changed && !place.dry_run {
            out.text.push_str(&self.unnamed(arg, &dir));
        }
        Ok(out)
    }
}

fn report(done: &Done, steps: &[Match], changed: bool, dry_run: bool) -> Out {
    let mut text = done.title.clone();
    if !done.detail.is_empty() {
        let _ = write!(text, " ({})", done.detail);
    }
    text.push('.');
    for warning in done.warnings.iter().chain(&done.skipped) {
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
            "warnings": done.warnings.iter().chain(&done.skipped).collect::<Vec<_>>(),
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

/// Why nothing happened, and what to say instead: words that work, to be copied as they are.
fn not_understood(text: &str, scene: &Scene, mcp: bool) -> String {
    let near = actions::closest(text, scene, 3);
    // An agent cannot do what is wrong either, and a command needs none.
    let clear = near.mistake || near.command.is_some();
    let mut out = String::from(match clear {
        true => "Nothing changed.",
        false => "VeeCut cannot do exactly that by itself, so nothing changed.",
    });
    if let Some(why) = near.why {
        let _ = write!(out, " {why}");
    }
    if let Some((command, tool)) = near.command {
        let _ = match mcp {
            true => write!(out, "\nTry `{tool}`."),
            false => write!(out, "\nTry: veecut {command}"),
        };
    }
    for say in near.say.iter().chain(&near.like) {
        let _ = match mcp {
            true => write!(out, "\nTry `do` with {}", json!({ "request": say })),
            false => write!(out, "\nTry: veecut do {}", quoted(say)),
        };
    }
    if clear {
        return out;
    }
    let names = near.actions.iter();
    let names: Vec<String> = names.map(|a| format!("{} ({})", a.name, a.id)).collect();
    if !names.is_empty() {
        let _ = write!(out, "\nThe closest it has: {}", names.join(", "));
    } else if mcp {
        out.push_str("\n`actions` lists what it can do.");
    } else {
        out.push_str("\nWhat it can do: veecut do --list");
    }
    if mcp || crate::commands::in_agent_run() {
        out.push_str("\nOr do it with `ops`, or split it into simpler requests.");
    } else {
        let _ = write!(out, "\nAn agent can try: veecut agent {}", quoted(text));
    }
    out
}

/// How to have made what was asked for, once somebody saw its price.
fn costs_credits(paid: &Paid, mcp: bool) -> String {
    const FIRST: &str = "costs Higgsfield credits, so typed words do not start it";
    let make = |what: &str, media: &str, words: &str| {
        let prompt = if words.is_empty() {
            "WHAT IT IS"
        } else {
            words
        };
        match mcp {
            true => format!(
                "{what} {FIRST}. Call `generate_quote` with {} and tell the person the price.",
                json!({ "media": media, "prompt": prompt })
            ),
            false => format!(
                "{what} {FIRST}. This says the price and asks you:\n  veecut generate {media} --prompt {} --add",
                quoted(prompt)
            ),
        }
    };
    match paid {
        Paid::Song(words) => make("A song", "song", words),
        Paid::Sound(words) => make("A sound", "sound", words),
        Paid::Voice { text, voice } => {
            let voice = voice.as_deref().unwrap_or("higgsfield/NAME");
            let voice = voice.replacen('/', ":", 1);
            let text = if text.is_empty() { "WHAT TO SAY" } else { text };
            match mcp {
                true => format!(
                    "This voice {FIRST}. Call `say` with {}: it answers with the price. `voices` has the names.",
                    json!({ "text": text, "voice": voice })
                ),
                false => format!(
                    "This voice {FIRST}. This says the price and asks you:\n  veecut say {} --voice {voice}\n`veecut voices` has the names.",
                    quoted(text)
                ),
            }
        }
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
        let _ = write!(line, " {}", quoted(&format!("{id}={value}")));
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
    fn inputs_go_with_words_as_they_go_with_an_action() {
        let (_temp, ctx, _dir) = speech_project();
        let run = |request: &[&str]| {
            let try_out = DoArgs {
                dry_run: true,
                ..args(request)
            };
            ctx.do_command(try_out, &mut |_| {})
        };
        let steps = |request: &[&str]| match run(request) {
            Ok(out) => out.json["actions"].clone(),
            Err(error) => panic!("{request:?}: {error:#}"),
        };
        for request in [
            &["mute", "from=2", "to=0:04"][..],
            &["mute the video", "from=2", "to=0:04"],
            &["mute the video from=2 to=0:04"],
            &["mute", "the", "video", "from=2", "to=0:04"],
            &["from=2 to=0:04", "mute the video"],
            // What is given that way wins.
            &["mute the video from 0:01 to 0:03", "from=2", "to=0:04"],
        ] {
            let steps = steps(request);
            assert_eq!(steps[0]["action"], "mute", "{request:?}");
            assert_eq!(steps[0]["inputs"]["from"], "2", "{request:?}");
            assert_eq!(steps[0]["inputs"]["to"], "0:04", "{request:?}");
        }
        for request in [
            &["add a title", "text=Day 2", "at=0:05"][..],
            &["add a title text='Day 2' at=0:05"],
            &["add a title at=0:05 text=\"Day 2\""],
            &["add_title", "text=Day 2 at=0:05"],
        ] {
            let inputs = json!({ "text": "Day 2", "at": "0:05" });
            assert_eq!(steps(request)[0]["inputs"], inputs, "{request:?}");
        }
        // It goes to the one action that has it.
        let both = steps(&["add a title \"Hi\" and mute the video", "of=voice"]);
        assert_eq!(both[0]["inputs"], json!({ "text": "Hi" }));
        assert_eq!(both[1]["inputs"]["of"], "voice");
        for (request, says) in [
            (
                &["add a title \"Hi\" and add a fire sticker", "at=2"][..],
                "Add sticker",
            ),
            (&["mute the video", "pace=tight"], "It takes: of"),
            (&["from=2", "to=4"], "what to do"),
        ] {
            let error = format!("{:#}", run(request).err().unwrap());
            assert!(error.contains(says), "{request:?}: {error}");
        }
    }

    #[test]
    fn what_it_cannot_do_changes_nothing_and_names_what_it_can() {
        let (_temp, ctx, dir) = speech_project();
        let before = std::fs::read(dir.join(PROJECT_FILE)).unwrap();
        for (request, says) in [
            (
                vec!["slow down the best moment"],
                "Say which words, or give a time.\nTry: veecut do",
            ),
            (
                vec!["add the music nothere.mp3"],
                "There is no nothere.mp3 here",
            ),
            // Words that work, to copy.
            (
                vec!["cut the middle"],
                if cfg!(windows) {
                    "Try: veecut do \"cut 0:0"
                } else {
                    "Try: veecut do 'cut 0:0"
                },
            ),
            (vec!["undo that"], "Try: veecut undo"),
            (vec!["translate the captions"], "can't translate by itself"),
            (vec!["cut_pauses", "tight"], "pace=tight"),
            (vec!["cut_pauses", "pace=warp"], "natural"),
            (vec!["change_text"], "text"),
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
