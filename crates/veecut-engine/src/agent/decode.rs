//! What a run sends its caller ([`Output`]), and how the protocols describe the tools an agent
//! uses.

use std::time::Instant;

use super::{AgentKind, Unavailable, Usage};

/// Assistant text is kept separately from tool output and diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Answer(String),
    Log(String),
    /// Running totals for this call so far, earlier attempts included, sent after each line
    /// that reports usage. The last one is the total.
    Usage(Usage),
    /// The CLI reported an active render tool, or reported the last such tool finished.
    Rendering(bool),
    /// A tool started or finished. Updates for the same tool carry the same id.
    Step {
        id: String,
        kind: StepKind,
        label: String,
        detail: String,
        start: Option<Instant>,
        end: Option<Instant>,
        /// None while the step is running.
        ok: Option<bool>,
    },
    /// The latest checklist reported by the agent.
    Plan(Vec<PlanItem>),
    /// [`run_with_fallback`] gave up on `after.agent` and is starting `to`, whose program it
    /// found. Sent just before `to` starts, silent agents included; everything that follows
    /// comes from `to`.
    ///
    /// [`run_with_fallback`]: super::run_with_fallback
    Switched {
        to: AgentKind,
        after: Unavailable,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Command,
    Edit,
    Frame,
    Read,
    Render,
    Search,
    Tool,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanItem {
    pub text: String,
    pub state: PlanState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanState {
    Pending,
    InProgress,
    Done,
    Cancelled,
}

impl Output {
    /// The text of an answer or log line; empty for structured updates.
    pub fn text(&self) -> &str {
        match self {
            Self::Answer(text) | Self::Log(text) => text,
            Self::Usage(_)
            | Self::Rendering(_)
            | Self::Step { .. }
            | Self::Plan(_)
            | Self::Switched { .. } => "",
        }
    }
}

fn command_parts(command: &str) -> impl Iterator<Item = (&str, &str)> {
    fn words(segment: &str) -> Option<(&str, &str)> {
        let (exe, args) = segment.trim().split_once(char::is_whitespace)?;
        let exe = exe.trim_matches(['\'', '"']).rsplit(['/', '\\']).next()?;
        Some((exe, args.trim_start()))
    }
    command.split([';', '&', '|', '\n']).filter_map(|segment| {
        let (exe, args) = words(segment)?;
        if matches!(exe, "sh" | "bash" | "zsh") {
            let (flag, body) = args.split_once(char::is_whitespace)?;
            if matches!(flag, "-c" | "-lc" | "-cl") {
                return words(body.trim().trim_start_matches(['\'', '"']));
            }
        }
        Some((exe, args))
    })
}

fn veecut_action<'a>(exe: &str, args: &'a str) -> Option<&'a str> {
    if matches!(exe, "veecut" | "veecut.exe") {
        Some(args.split_whitespace().next()?.trim_matches(['\'', '"']))
    } else {
        None
    }
}

pub(super) fn is_render_command(command: &str) -> bool {
    command_parts(command).any(|(exe, args)| veecut_action(exe, args) == Some("render"))
}

pub(super) struct StepDescription {
    pub(super) kind: StepKind,
    running: &'static str,
    done: &'static str,
    count_ops: bool,
    input: String,
}

impl StepDescription {
    pub(super) fn new(
        kind: StepKind,
        running: &'static str,
        done: &'static str,
        input: &str,
    ) -> Self {
        let mut excerpt = String::new();
        append_step_excerpt(&mut excerpt, input);
        Self {
            kind,
            running,
            done,
            count_ops: false,
            input: excerpt,
        }
    }

    pub(super) fn output(
        &self,
        id: String,
        start: Option<Instant>,
        end: Option<Instant>,
        ok: Option<bool>,
        result: &str,
    ) -> Output {
        let label = if ok == Some(true)
            && self.count_ops
            && let Some(changes) = ops_count(result)
        {
            let unit = if changes == 1 { "change" } else { "changes" };
            format!("{}, {changes} {unit}", self.done)
        } else {
            if end.is_some() {
                self.done
            } else {
                self.running
            }
            .into()
        };
        let mut detail = String::new();
        if ok == Some(false) {
            append_step_excerpt(&mut detail, result);
            append_step_excerpt(&mut detail, &self.input);
        } else {
            append_step_excerpt(&mut detail, &self.input);
            append_step_excerpt(&mut detail, result);
        }
        Output::Step {
            id,
            kind: self.kind,
            label,
            detail,
            start,
            end,
            ok,
        }
    }
}

// ponytail: keep readable excerpts; the agent's existing raw log has full records.
fn append_step_excerpt(detail: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if !detail.is_empty() {
        detail.push_str("\n\n");
    }
    let end = text.floor_char_boundary(4_000);
    detail.push_str(&text[..end]);
    if end < text.len() {
        detail.push_str("\n…");
    }
}

fn ops_count(result: &str) -> Option<usize> {
    if result.trim_start().starts_with('{') {
        let report: serde_json::Value = serde_json::from_str(result).ok()?;
        return Some(report["applied"].as_array()?.len());
    }
    // The text receipt starts with one bullet per applied operation.
    let count = result
        .lines()
        .take_while(|line| line.starts_with("- "))
        .count();
    (count > 0).then_some(count)
}

pub(super) fn describe_veecut(action: &str, input: &str) -> Option<StepDescription> {
    use StepKind::*;
    let (kind, running, done) = match action {
        "ops" => (Edit, "Running veecut ops", "Ran veecut ops"),
        "do" => (Edit, "Making the change", "Made the change"),
        "actions" => (Read, "Looking for next steps", "Looked for next steps"),
        "cut-phrase" | "cut_phrase" => (Edit, "Cutting spoken words", "Cut spoken words"),
        "transcript-search" | "transcript_search" => {
            (Read, "Searching the transcript", "Searched the transcript")
        }
        "frame" | "frames" => (Frame, "Making a check frame", "Made a check frame"),
        "render" => (Render, "Rendering the video", "Rendered the video"),
        "say" => (Edit, "Making the voice-over", "Made the voice-over"),
        "voices" => (Read, "Looking at the voices", "Looked at the voices"),
        "status" => (Read, "Checking the project", "Checked the project"),
        "higgsfield_status" | "generate_models" => {
            (Read, "Checking Higgsfield", "Checked Higgsfield")
        }
        "generate_quote" => (
            Read,
            "Checking the Higgsfield price",
            "Checked the Higgsfield price",
        ),
        // The CLI's `veecut generate ... --cost` only quotes.
        "generate" if input.contains("--cost") => (
            Read,
            "Checking the Higgsfield price",
            "Checked the Higgsfield price",
        ),
        "generate" => (
            Edit,
            "Making media with Higgsfield",
            "Made media with Higgsfield",
        ),
        "generate_wait" => (Tool, "Waiting for Higgsfield", "Waited for Higgsfield"),
        _ => return None,
    };
    let mut step = StepDescription::new(kind, running, done, input);
    step.count_ops = action == "ops";
    Some(step)
}

pub(super) fn describe_command(command: &str) -> StepDescription {
    use StepKind::*;
    for (exe, args) in command_parts(command) {
        if let Some(step) =
            veecut_action(exe, args).and_then(|action| describe_veecut(action, command))
        {
            return step;
        }
        if matches!(exe, "cat" | "head" | "tail" | "sed" | "jq" | "rg" | "grep")
            && args.contains("transcript.json")
        {
            return StepDescription::new(
                Read,
                "Reading the transcript",
                "Read the transcript",
                command,
            );
        }
    }
    StepDescription::new(Command, "Running a command", "Ran a command", command)
}

pub(super) fn describe_tool(tool: &str, input: &serde_json::Value) -> StepDescription {
    use StepKind::*;
    if let Some(command) = input["command"].as_str() {
        return describe_command(command);
    }
    let path = input["file_path"]
        .as_str()
        .or(input["filePath"].as_str())
        .or(input["path"].as_str());
    if let Some(action) = tool
        .strip_prefix("mcp__veecut__")
        .or_else(|| tool.strip_prefix("veecut_"))
        && let Some(step) = describe_veecut(action, path.unwrap_or(tool))
    {
        return step;
    }
    let (kind, running, done) = match tool {
        "Read" | "read" if path.is_some_and(|path| path.ends_with("transcript.json")) => {
            (Read, "Reading the transcript", "Read the transcript")
        }
        "Read" | "read"
            if path.is_some_and(|path| {
                [".png", ".jpg", ".jpeg", ".webp"]
                    .iter()
                    .any(|ext| path.ends_with(ext))
            }) =>
        {
            (Frame, "Looking at a frame", "Looked at a frame")
        }
        "view_image" => (Frame, "Looking at a frame", "Looked at a frame"),
        "Read" | "read" => (Read, "Reading a file", "Read a file"),
        "Edit" | "edit" | "Write" | "write" => (Edit, "Updating a file", "Updated a file"),
        "Grep" | "grep" | "Glob" | "glob" => {
            (Search, "Searching project files", "Searched project files")
        }
        "WebSearch" | "websearch" => (Search, "Searching the web", "Searched the web"),
        "Bash" | "bash" => (Command, "Running a command", "Ran a command"),
        "TodoWrite" | "todowrite" => (Tool, "Updating the plan", "Updated the plan"),
        _ => (Tool, "Using a tool", "Used a tool"),
    };
    StepDescription::new(kind, running, done, path.unwrap_or(tool))
}

pub(super) fn emit_plan(items: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
    let Some(items) = items.as_array() else {
        return;
    };
    emit(Output::Plan(
        items
            .iter()
            .filter_map(|item| {
                let text = item["content"]
                    .as_str()
                    .or(item["text"].as_str())?
                    .to_owned();
                let state = match item["status"].as_str() {
                    Some("completed") => PlanState::Done,
                    Some("in_progress") => PlanState::InProgress,
                    Some("cancelled" | "canceled") => PlanState::Cancelled,
                    _ if item["completed"] == true => PlanState::Done,
                    _ => PlanState::Pending,
                };
                Some(PlanItem { text, state })
            })
            .collect(),
    ));
}

pub(super) fn result_text(value: &serde_json::Value) -> &str {
    value
        .as_str()
        .or_else(|| {
            value
                .as_array()?
                .iter()
                .find_map(|block| block["text"].as_str())
        })
        .unwrap_or("")
}

pub(super) fn command_error(exit: Option<i64>, status: &str) -> String {
    if status == "declined" {
        "Command was declined.".into()
    } else if let Some(code) = exit {
        format!("Command exited with code {code}.")
    } else {
        "The agent reported that this step failed.".into()
    }
}
