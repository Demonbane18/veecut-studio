//! Turns an agent's output lines into [`Output`] and reads the failures the CLI reports in its
//! own events.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::anyhow;

use super::models::antigravity_signed_out;
use super::process::Stream;
use super::{
    ANTIGRAVITY_HYDROGEN, AgentKind, FailureKind, Unavailable, Usage, antigravity_veecut_denied,
    capped,
};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OutputFormat {
    Plain,
    Codex,
    OpenCode,
    Claude,
    Antigravity,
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

fn is_render_command(command: &str) -> bool {
    command_parts(command).any(|(exe, args)| veecut_action(exe, args) == Some("render"))
}

pub(super) struct StepDescription {
    kind: StepKind,
    running: &'static str,
    done: &'static str,
    count_ops: bool,
    input: String,
}

impl StepDescription {
    fn new(kind: StepKind, running: &'static str, done: &'static str, input: &str) -> Self {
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

    fn output(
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

fn describe_veecut(action: &str, input: &str) -> Option<StepDescription> {
    use StepKind::*;
    let (kind, running, done) = match action {
        "ops" => (Edit, "Running veecut ops", "Ran veecut ops"),
        "cut-phrase" | "cut_phrase" => (Edit, "Cutting spoken words", "Cut spoken words"),
        "transcript-search" | "transcript_search" => {
            (Read, "Searching the transcript", "Searched the transcript")
        }
        "frame" | "frames" => (Frame, "Making a check frame", "Made a check frame"),
        "render" => (Render, "Rendering the video", "Rendered the video"),
        "status" => (Read, "Checking the project", "Checked the project"),
        _ => return None,
    };
    let mut step = StepDescription::new(kind, running, done, input);
    step.count_ops = action == "ops";
    Some(step)
}

fn describe_command(command: &str) -> StepDescription {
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

fn describe_tool(tool: &str, input: &serde_json::Value) -> StepDescription {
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

fn emit_plan(items: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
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

fn result_text(value: &serde_json::Value) -> &str {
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

fn describe_codex_item(item: &serde_json::Value) -> Option<StepDescription> {
    use StepKind::*;
    let step = match item["type"].as_str()? {
        "command_execution" => describe_command(item["command"].as_str().unwrap_or_default()),
        "mcp_tool_call" => {
            let tool = item["tool"].as_str()?;
            if item["server"] == "veecut"
                && let Some(step) = describe_veecut(tool, tool)
            {
                return Some(step);
            }
            describe_tool(tool, &item["arguments"])
        }
        "file_change" => {
            let paths = item["changes"]
                .as_array()?
                .iter()
                .filter_map(|change| change["path"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            StepDescription::new(Edit, "Updating files", "Updated files", &paths)
        }
        "web_search" => StepDescription::new(
            Search,
            "Searching the web",
            "Searched the web",
            item["query"].as_str().unwrap_or_default(),
        ),
        "collab_tool_call" => StepDescription::new(
            Tool,
            "Working with another agent",
            "Worked with another agent",
            item["tool"].as_str().unwrap_or_default(),
        ),
        "error" => StepDescription::new(Error, "Agent hit an error", "Agent hit an error", ""),
        _ => return None,
    };
    Some(step)
}

fn command_error(exit: Option<i64>, status: &str) -> String {
    if status == "declined" {
        "Command was declined.".into()
    } else if let Some(code) = exit {
        format!("Command exited with code {code}.")
    } else {
        "The agent reported that this step failed.".into()
    }
}

/// [`FailureKind::SignedOut`] or [`FailureKind::Limit`] when the lowercased `text` holds one of
/// their phrases.
fn phrase_kind(text: &str, signed_out: &[&str], limit: &[&str]) -> Option<FailureKind> {
    let has = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    if has(signed_out) {
        Some(FailureKind::SignedOut)
    } else if has(limit) {
        Some(FailureKind::Limit)
    } else {
        None
    }
}

/// The kind the text of an `is_error` Claude result names, for a run whose assistant-level
/// `error` code named none.
fn claude_result_kind(text: &str) -> Option<FailureKind> {
    phrase_kind(
        &text.to_lowercase(),
        &[
            "not logged in",
            "please run /login",
            "invalid api key",
            "oauth token",
        ],
        &[
            "usage limit reached",
            "hit your limit",
            "credit balance is too low",
            "rate limit",
        ],
    )
}

/// The kind the message of a Codex `turn.failed` names.
fn codex_failure_kind(message: &str) -> Option<FailureKind> {
    let text = message.to_lowercase();
    phrase_kind(
        &text,
        &["401 unauthorized", "not logged in", "missing bearer"],
        &[
            "usage limit",
            "usage_limit_reached",
            "quota exceeded",
            "429 too many requests",
        ],
    )
    .or_else(|| {
        let missing = text.contains("model_not_found")
            || (text.contains("model") && text.contains("does not exist"));
        missing.then_some(FailureKind::ModelUnavailable)
    })
}

/// Antigravity's own test for a used-up quota or a rate limit, on its `result.error`.
fn antigravity_limit(error: &str) -> bool {
    regex::Regex::new(r"(?i)resource_exhausted|quota|\b429\b|exhausted your capacity|rate.?limit")
        .is_ok_and(|regex| regex.is_match(error))
}

/// Turns an agent's output lines into [`Output`] and keeps the run's running usage.
pub(super) struct Decoder {
    pub(super) format: OutputFormat,
    /// The model the default command runs with, named in failure messages.
    pub(super) model: Option<String>,
    pub(super) usage: Usage,
    /// Claude: the latest usage per assistant message id, so a stopped run still counts.
    pub(super) claude_messages: HashMap<String, Usage>,
    /// Claude: the `result` event has set the final totals.
    pub(super) claude_done: bool,
    /// Claude: the kind its latest main-thread assistant-level `error` code names.
    pub(super) claude_error: Option<FailureKind>,
    /// Codex: the thread id from `thread.started`.
    pub(super) codex_thread: Option<String>,
    pub(super) antigravity_sent_answer: bool,
    pub(super) antigravity_denied_veecut: bool,
    /// Antigravity: command lines its permission check refused, from its failed tool steps.
    pub(super) antigravity_denied: Vec<String>,
    /// A failure the CLI reported in its own error events or fields.
    pub(super) failure: Option<Reported>,
    pub(super) render_tools: HashSet<String>,
    pub(super) pending_steps: HashMap<String, (Instant, StepDescription)>,
}

fn count(value: &serde_json::Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// Claude's `usage` object (also the shape inside each assistant message).
fn claude_usage(usage: &serde_json::Value) -> Usage {
    Usage {
        input_tokens: count(&usage["input_tokens"]),
        output_tokens: count(&usage["output_tokens"]),
        cached_tokens: count(&usage["cache_creation_input_tokens"])
            + count(&usage["cache_read_input_tokens"]),
        ..Usage::default()
    }
}

impl Decoder {
    pub(super) fn new(format: OutputFormat) -> Self {
        Decoder {
            format,
            model: None,
            usage: Usage::default(),
            claude_messages: HashMap::new(),
            claude_done: false,
            claude_error: None,
            codex_thread: None,
            antigravity_sent_answer: false,
            antigravity_denied_veecut: false,
            antigravity_denied: Vec::new(),
            failure: None,
            render_tools: HashSet::new(),
            pending_steps: HashMap::new(),
        }
    }

    /// Sends what `line` means: its answer or else the line as a log, then the running usage
    /// when the line reported any.
    pub(super) fn decode(&mut self, stream: Stream, line: String, emit: &mut dyn FnMut(Output)) {
        if stream == Stream::Stderr {
            if self.format == OutputFormat::Antigravity {
                self.antigravity_denied_veecut |= antigravity_veecut_denied(&line);
                if antigravity_signed_out(&line) {
                    let signed_out = Unavailable::reported(
                        AgentKind::Antigravity,
                        FailureKind::SignedOut,
                        None,
                        &line,
                    );
                    // As before, it fails the run whatever the exit code.
                    self.failure = Some(Reported {
                        error: signed_out.into(),
                        terminal: true,
                    });
                }
            }
            return emit(Output::Log(line));
        }
        if self.format == OutputFormat::Plain {
            return emit(Output::Answer(line));
        }
        let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&line) else {
            return emit(Output::Log(line));
        };
        if self.format == OutputFormat::Antigravity {
            return self.decode_antigravity(&mut json, line, emit);
        }
        let reported = self.record(&json);
        self.note_failure(&json);
        let was_rendering = !self.render_tools.is_empty();
        self.track_render(&json);
        let answer = match self.format {
            OutputFormat::Codex
                if json["type"] == "item.completed" && json["item"]["type"] == "agent_message" =>
            {
                json.pointer_mut("/item/text").map(serde_json::Value::take)
            }
            OutputFormat::OpenCode if json["type"] == "text" => {
                json.pointer_mut("/part/text").map(serde_json::Value::take)
            }
            // Subagent (sidechain) text stays in the log, and so does the synthetic message
            // that carries Claude's own error (a top-level `error`).
            OutputFormat::Claude
                if json["type"] == "assistant"
                    && json["parent_tool_use_id"].is_null()
                    && json["error"].is_null() =>
            {
                let text: Vec<&str> = json["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .filter(|text| !text.is_empty())
                    .collect();
                (!text.is_empty()).then(|| text.join("\n\n").into())
            }
            _ => None,
        };
        emit(match answer {
            Some(serde_json::Value::String(text)) => Output::Answer(text),
            _ => Output::Log(line),
        });
        if reported {
            emit(Output::Usage(self.usage.clone()));
        }
        let rendering = !self.render_tools.is_empty();
        if rendering != was_rendering {
            emit(Output::Rendering(rendering));
        }
        self.activity(&json, emit);
    }

    fn decode_antigravity(
        &mut self,
        event: &mut serde_json::Value,
        line: String,
        emit: &mut dyn FnMut(Output),
    ) {
        let answer = match event["event"].as_str() {
            Some("init") => {
                self.usage.free_plan_quota = event["init"]["model"]
                    .as_str()
                    .is_some_and(|model| ANTIGRAVITY_HYDROGEN.contains(&model));
                None
            }
            Some("step_update") if event["step_update"]["step_type"] == "agent_response" => {
                event.pointer_mut("/step_update/text_delta")
            }
            Some("result")
                if !self.antigravity_sent_answer && event["result"]["status"] == "SUCCESS" =>
            {
                event.pointer_mut("/result/response")
            }
            _ => None,
        };
        if let Some(serde_json::Value::String(text)) = answer.map(serde_json::Value::take)
            && !text.is_empty()
        {
            self.antigravity_sent_answer = true;
            emit(Output::Answer(text));
        } else {
            emit(Output::Log(line));
        }
        match event["event"].as_str() {
            Some("step_update") if event["step_update"]["step_type"] == "tool" => {
                self.antigravity_step(&event["step_update"], emit);
            }
            Some("result") => {
                let result = &event["result"];
                // The final event decides: it replaces a sign-in failure read from stderr before
                // it, and a denied action outranks the status it ends with.
                let failure = if result["denied_actions"]
                    .as_array()
                    .is_some_and(|denied| !denied.is_empty())
                {
                    // `denied_actions` names only the tool; the command lines come from the
                    // steps that failed the permission check.
                    let what = if self.antigravity_denied.is_empty() {
                        "was denied a shell action".to_owned()
                    } else {
                        let commands: Vec<String> = self
                            .antigravity_denied
                            .iter()
                            .map(|command| format!("`{command}`"))
                            .collect();
                        format!("was not allowed to run {}", commands.join(", "))
                    };
                    Some(anyhow!(capped(format!(
                        "{} {what}. In VeeCut runs it may run `veecut` commands, each on its own, and what your own Antigravity rules allow.",
                        AgentKind::Antigravity.label()
                    ))))
                } else if let Some(status) = result["status"]
                    .as_str()
                    .filter(|status| *status != "SUCCESS")
                {
                    let error = result["error"].as_str().unwrap_or_default().trim();
                    let kind = if antigravity_signed_out(error) {
                        Some(FailureKind::SignedOut)
                    } else if antigravity_limit(error) {
                        Some(FailureKind::Limit)
                    } else {
                        None
                    };
                    Some(match kind {
                        Some(kind) => {
                            Unavailable::reported(AgentKind::Antigravity, kind, None, error).into()
                        }
                        None if error.is_empty() => {
                            anyhow!("Antigravity ended with status {status}.")
                        }
                        None => anyhow!(error.to_owned()),
                    })
                } else {
                    None
                };
                self.failure = failure.map(|error| Reported {
                    error,
                    terminal: true,
                });
                let reported = &result["usage"];
                if reported.is_object() {
                    // Google's totals include cache reads in input and thinking in output.
                    self.usage.cached_tokens = count(&reported["cache_read_tokens"]);
                    self.usage.input_tokens =
                        count(&reported["input_tokens"]).saturating_sub(self.usage.cached_tokens);
                    self.usage.output_tokens = count(&reported["output_tokens"]);
                    self.usage.turns = result["num_turns"].as_u64();
                    emit(Output::Usage(self.usage.clone()));
                }
            }
            _ => {}
        }
    }

    fn antigravity_step(&mut self, update: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
        let Some(index) = update["step_index"].as_u64() else {
            return;
        };
        let id = index.to_string();
        let info = &update["tool_info"];
        let describe = || {
            let tool = info["name"]
                .as_str()
                .or(update["tool_name"].as_str())
                .unwrap_or_default();
            let inputs = &info["parameters"];
            match tool {
                "run_command" => describe_command(
                    inputs["CommandLine"]
                        .as_str()
                        .or(inputs["command"].as_str())
                        .unwrap_or_default(),
                ),
                "view_file" => describe_tool("read", inputs),
                "write_to_file" | "replace_file_content" | "multi_replace_file_content" => {
                    describe_tool("edit", inputs)
                }
                _ => describe_tool(tool, inputs),
            }
        };
        let now = Instant::now();
        let was_rendering = !self.render_tools.is_empty();
        match update["state"].as_str() {
            Some("ACTIVE") if !self.pending_steps.contains_key(&id) => {
                let step = describe();
                // An ACTIVE event may announce the tool before supplying its command.
                if step.kind == StepKind::Command && info["parameters"].is_null() {
                    return;
                }
                let rendering = step.kind == StepKind::Render;
                self.begin_step(&id, step, now, emit);
                if rendering {
                    self.render_tools.insert(id);
                }
            }
            // ERROR is a finished step that failed.
            Some(state @ ("DONE" | "ERROR")) => {
                self.render_tools.remove(&id);
                let (observed, step) = self
                    .pending_steps
                    .remove(&id)
                    .map_or_else(|| (None, describe()), |(start, step)| (Some(start), step));
                let start = update["duration_seconds"]
                    .as_f64()
                    .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                    .and_then(|duration| now.checked_sub(duration))
                    .or(observed);
                let ok = state == "DONE" && info["error"].is_null();
                let result = if ok {
                    result_text(&info["output"])
                } else {
                    info["error"]["message"]
                        .as_str()
                        .unwrap_or("The agent reported that this step failed.")
                };
                let inputs = &info["parameters"];
                if state == "ERROR"
                    && result
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("permission check failed")
                    && let Some(command) = inputs["CommandLine"]
                        .as_str()
                        .or(inputs["command"].as_str())
                {
                    let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !command.is_empty() && !self.antigravity_denied.contains(&command) {
                        self.antigravity_denied.push(command);
                    }
                }
                emit(step.output(id, start, Some(now), Some(ok), result));
            }
            _ => {}
        }
        let rendering = !self.render_tools.is_empty();
        if rendering != was_rendering {
            emit(Output::Rendering(rendering));
        }
    }

    fn activity(&mut self, event: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
        let event_type = event["type"].as_str().unwrap_or_default();
        match self.format {
            OutputFormat::Claude if matches!(event_type, "assistant" | "user") => {
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("tool_use") => {
                            let (Some(id), Some(tool)) =
                                (block["id"].as_str(), block["name"].as_str())
                            else {
                                continue;
                            };
                            if tool == "TodoWrite" && event["parent_tool_use_id"].is_null() {
                                emit_plan(&block["input"]["todos"], emit);
                            }
                            self.begin_step(
                                id,
                                describe_tool(tool, &block["input"]),
                                Instant::now(),
                                emit,
                            );
                        }
                        Some("tool_result") => {
                            let Some(id) = block["tool_use_id"].as_str() else {
                                continue;
                            };
                            let Some((start, step)) = self.pending_steps.remove(id) else {
                                continue;
                            };
                            let ok = block["is_error"] != true;
                            let mut result = result_text(&block["content"]);
                            if !ok && result.trim().is_empty() {
                                result = "The agent reported that this step failed.";
                            }
                            emit(step.output(
                                id.into(),
                                Some(start),
                                Some(Instant::now()),
                                Some(ok),
                                result,
                            ));
                        }
                        _ => {}
                    }
                }
            }
            OutputFormat::OpenCode if event_type == "tool_use" => {
                let part = &event["part"];
                let state = &part["state"];
                let (Some(tool), Some(status)) = (part["tool"].as_str(), state["status"].as_str())
                else {
                    return;
                };
                if tool == "todowrite" && status == "completed" {
                    emit_plan(&state["input"]["todos"], emit);
                }
                let Some(id) = part["id"].as_str().or(part["callID"].as_str()) else {
                    return;
                };
                let now = Instant::now();
                match status {
                    "running" => {
                        self.begin_step(id, describe_tool(tool, &state["input"]), now, emit);
                    }
                    "completed" | "error" => {
                        let exit = if tool == "bash" {
                            state["metadata"].get("exit")
                        } else {
                            None
                        };
                        let ok = status == "completed"
                            && exit.is_none_or(|code| code.as_i64() == Some(0));
                        let output = if status == "error" {
                            &state["error"]
                        } else {
                            &state["output"]
                        };
                        let start = state["time"]["end"]
                            .as_u64()
                            .zip(state["time"]["start"].as_u64())
                            .and_then(|(end, start)| {
                                now.checked_sub(Duration::from_millis(end.checked_sub(start)?))
                            });
                        let fallback;
                        let mut result = result_text(output);
                        if !ok && result.trim().is_empty() {
                            fallback =
                                command_error(exit.and_then(serde_json::Value::as_i64), status);
                            result = &fallback;
                        }
                        let (start, step) = match self.pending_steps.remove(id) {
                            Some((observed, step)) => (start.or(Some(observed)), step),
                            None => (start, describe_tool(tool, &state["input"])),
                        };
                        emit(step.output(id.into(), start, Some(now), Some(ok), result));
                    }
                    _ => {}
                }
            }
            OutputFormat::Codex
                if matches!(
                    event_type,
                    "item.started" | "item.updated" | "item.completed"
                ) =>
            {
                let item = &event["item"];
                if item["type"] == "todo_list" {
                    return emit_plan(&item["items"], emit);
                }
                let Some(id) = item["id"].as_str() else {
                    return;
                };
                let now = Instant::now();
                if event_type == "item.started" {
                    if let Some(step) = describe_codex_item(item) {
                        self.begin_step(id, step, now, emit);
                    }
                } else if event_type == "item.completed" {
                    let (start, step) = match self.pending_steps.remove(id) {
                        Some((start, step)) => (Some(start), step),
                        None => {
                            let Some(step) = describe_codex_item(item) else {
                                return;
                            };
                            (None, step)
                        }
                    };
                    let status = item["status"].as_str().unwrap_or_default();
                    let exit = item["exit_code"].as_i64();
                    let ok = step.kind != StepKind::Error
                        && !matches!(status, "failed" | "declined")
                        && exit.unwrap_or(0) == 0;
                    let fallback;
                    let mut result = item["error"]["message"]
                        .as_str()
                        .or(item["message"].as_str())
                        .or(item["aggregated_output"].as_str())
                        .unwrap_or_else(|| result_text(&item["result"]["content"]));
                    if !ok && result.trim().is_empty() {
                        fallback = command_error(exit, status);
                        result = &fallback;
                    }
                    emit(step.output(id.into(), start, Some(now), Some(ok), result));
                }
            }
            _ => {}
        }
    }

    fn begin_step(
        &mut self,
        id: &str,
        step: StepDescription,
        now: Instant,
        emit: &mut dyn FnMut(Output),
    ) {
        if self.pending_steps.contains_key(id) {
            return;
        }
        emit(step.output(id.into(), Some(now), None, None, ""));
        self.pending_steps.insert(id.into(), (now, step));
    }

    /// ponytail: only explicit VeeCut render commands and reported tool lifecycles. A CLI
    /// without tool-start events still gets the normal timeout; don't infer work from prose.
    fn track_render(&mut self, event: &serde_json::Value) {
        use serde_json::Value;
        let event_type = event["type"].as_str().unwrap_or_default();
        let mut tool = |id: &Value, command: &Value, started: bool| {
            if let Some(id) = id.as_str() {
                if started {
                    if command.as_str().is_some_and(is_render_command) {
                        self.render_tools.insert(id.to_owned());
                    }
                } else {
                    self.render_tools.remove(id);
                }
            }
        };
        match (self.format, event_type) {
            (OutputFormat::Codex, "item.started" | "item.completed")
                if event["item"]["type"] == "command_execution" =>
            {
                let item = &event["item"];
                tool(&item["id"], &item["command"], event_type == "item.started");
            }
            (OutputFormat::OpenCode, "tool_use") if event["part"]["tool"] == "bash" => {
                let part = &event["part"];
                let state = &part["state"];
                match state["status"].as_str() {
                    Some("running") => tool(&part["id"], &state["input"]["command"], true),
                    Some("completed" | "error") => tool(&part["id"], &Value::Null, false),
                    _ => {}
                }
            }
            (OutputFormat::Claude, "assistant" | "user") => {
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("tool_use") if block["name"] == "Bash" => {
                            tool(&block["id"], &block["input"]["command"], true);
                        }
                        Some("tool_result") => tool(&block["tool_use_id"], &Value::Null, false),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// Keeps a failure the CLI reports in its own error events and fields: Claude's main-thread
    /// assistant-level `error` and an `is_error` result, Codex's `turn.failed` and OpenCode's
    /// `error` events (Antigravity's are read in [`Decoder::decode_antigravity`]). Assistant
    /// text and tool output are never read, so a reply that quotes "rate limit" cannot fail a
    /// run or switch agents; Codex's `error` events only report reconnects.
    fn note_failure(&mut self, event: &serde_json::Value) {
        match (self.format, event["type"].as_str().unwrap_or_default()) {
            (OutputFormat::Claude, "assistant") if event["parent_tool_use_id"].is_null() => {
                let Some(code) = event["error"].as_str() else {
                    return;
                };
                let kind = match code {
                    "authentication_failed" | "oauth_org_not_allowed" => {
                        Some(FailureKind::SignedOut)
                    }
                    "rate_limit" | "billing_error" => Some(FailureKind::Limit),
                    _ => None,
                };
                self.claude_error = kind;
                let text = result_text(&event["message"]["content"]);
                let said = if text.trim().is_empty() { code } else { text };
                self.failure = Some(self.reported(AgentKind::Claude, kind, said, false));
            }
            (OutputFormat::Claude, "result") => {
                self.failure = (event["is_error"] == true).then(|| {
                    let said = event["result"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .or(event["subtype"].as_str())
                        .unwrap_or("an error");
                    let kind = self.claude_error.or_else(|| claude_result_kind(said));
                    self.reported(AgentKind::Claude, kind, said, true)
                });
            }
            (OutputFormat::Codex, "turn.failed") => {
                let said = event["error"]["message"]
                    .as_str()
                    .unwrap_or("the turn failed");
                let kind = codex_failure_kind(said);
                self.failure = Some(self.reported(AgentKind::Codex, kind, said, true));
            }
            (OutputFormat::OpenCode, "error") => {
                let error = &event["error"];
                let name = error["name"].as_str().unwrap_or_default();
                let kind = match error["data"]["statusCode"].as_u64() {
                    Some(401 | 403) => Some(FailureKind::SignedOut),
                    Some(429) => Some(FailureKind::Limit),
                    _ if matches!(name, "ProviderModelNotFoundError" | "ModelNotFoundError") => {
                        Some(FailureKind::ModelUnavailable)
                    }
                    _ => None,
                };
                let said = error["data"]["message"]
                    .as_str()
                    .filter(|message| !message.trim().is_empty())
                    .or(Some(name).filter(|name| !name.is_empty()))
                    .unwrap_or("an error");
                self.failure = Some(self.reported(AgentKind::OpenCode, kind, said, false));
            }
            _ => {}
        }
    }

    /// `said`, the CLI's own words, as the run's error: [`Unavailable`] when `kind` is known,
    /// else an ordinary error that names who said it.
    fn reported(
        &self,
        agent: AgentKind,
        kind: Option<FailureKind>,
        said: &str,
        terminal: bool,
    ) -> Reported {
        let error: anyhow::Error = match kind {
            Some(kind) => Unavailable::reported(agent, kind, self.model.as_deref(), said).into(),
            None => anyhow!(capped(format!("{} said: {}", agent.label(), said.trim()))),
        };
        Reported { error, terminal }
    }

    /// Adds the usage `json` reports to the running totals; false when it reports none.
    fn record(&mut self, json: &serde_json::Value) -> bool {
        let usage = &mut self.usage;
        match (self.format, json["type"].as_str().unwrap_or("")) {
            (OutputFormat::OpenCode, "step_finish") => {
                let tokens = &json["part"]["tokens"];
                usage.input_tokens += count(&tokens["input"]);
                usage.output_tokens += count(&tokens["output"]) + count(&tokens["reasoning"]);
                usage.cached_tokens +=
                    count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"]);
                if let Some(cost) = json["part"]["cost"].as_f64() {
                    *usage.cost_usd.get_or_insert(0.0) += cost;
                }
                *usage.turns.get_or_insert(0) += 1;
                let prompt = count(&tokens["input"])
                    + count(&tokens["cache"]["read"])
                    + count(&tokens["cache"]["write"]);
                if usage.first_request_input_tokens.is_none() && prompt > 0 {
                    usage.first_request_input_tokens = Some(prompt);
                }
            }
            (OutputFormat::Codex, "thread.started") => {
                // The native session file for this thread holds the first request's size.
                self.codex_thread = json["thread_id"].as_str().map(str::to_owned);
                return false;
            }
            (OutputFormat::Codex, "turn.completed") => {
                // Codex counts cached tokens inside input_tokens.
                let reported = &json["usage"];
                let cached = count(&reported["cached_input_tokens"]);
                usage.input_tokens += count(&reported["input_tokens"]).saturating_sub(cached);
                usage.output_tokens += count(&reported["output_tokens"]);
                usage.cached_tokens += cached;
                *usage.turns.get_or_insert(0) += 1;
            }
            (OutputFormat::Claude, "assistant") if !self.claude_done => {
                let message = &json["message"];
                let Some(id) = message["id"]
                    .as_str()
                    .filter(|_| message["usage"].is_object())
                else {
                    return false;
                };
                self.claude_messages
                    .insert(id.to_owned(), claude_usage(&message["usage"]));
                usage.input_tokens = self.claude_messages.values().map(|u| u.input_tokens).sum();
                usage.output_tokens = self.claude_messages.values().map(|u| u.output_tokens).sum();
                usage.cached_tokens = self.claude_messages.values().map(|u| u.cached_tokens).sum();
                let first = claude_usage(&message["usage"]);
                if usage.first_request_input_tokens.is_none()
                    && json["parent_tool_use_id"].is_null()
                    && first.input_tokens + first.cached_tokens > 0
                {
                    usage.first_request_input_tokens =
                        Some(first.input_tokens + first.cached_tokens);
                }
            }
            (OutputFormat::Claude, "result") => {
                // modelUsage covers subagents too (ultracode); usage is the main thread.
                let mut total = Usage::default();
                for model in json["modelUsage"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.values())
                {
                    total.input_tokens += count(&model["inputTokens"]);
                    total.output_tokens += count(&model["outputTokens"]);
                    total.cached_tokens += count(&model["cacheReadInputTokens"])
                        + count(&model["cacheCreationInputTokens"]);
                }
                if total.total_tokens() == 0 {
                    total = claude_usage(&json["usage"]);
                }
                if total.total_tokens() > 0 {
                    usage.input_tokens = total.input_tokens;
                    usage.output_tokens = total.output_tokens;
                    usage.cached_tokens = total.cached_tokens;
                }
                usage.cost_usd = json["total_cost_usd"].as_f64().or(usage.cost_usd);
                usage.turns = json["num_turns"].as_u64().or(usage.turns);
                self.claude_done = true;
            }
            _ => return false,
        }
        true
    }
}

/// A failure the CLI reported in its own error events or fields, and whether it came from the
/// event that ends the run, which makes it fail even a zero exit.
pub(super) struct Reported {
    pub(super) error: anyhow::Error,
    pub(super) terminal: bool,
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use crate::agent::OPENCODE_DEFAULT_MODEL;

    /// Decodes every line as stdout, in order.
    fn decode_all(format: OutputFormat, lines: &[&str]) -> Vec<Output> {
        let mut decoder = Decoder::new(format);
        let mut out = Vec::new();
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |o| out.push(o));
        }
        out
    }

    fn last_usage(out: &[Output]) -> Usage {
        out.iter()
            .rev()
            .find_map(|o| match o {
                Output::Usage(usage) => Some(usage.clone()),
                _ => None,
            })
            .expect("a usage snapshot")
    }

    /// Decodes every line as stdout for a run of `model`; returns the output and the failure
    /// the CLI reported.
    fn decode_failure(
        format: OutputFormat,
        model: Option<&str>,
        lines: &[&str],
    ) -> (Vec<Output>, Option<Reported>) {
        let mut decoder = Decoder {
            model: model.map(str::to_owned),
            ..Decoder::new(format)
        };
        let mut out = Vec::new();
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |o| out.push(o));
        }
        (out, decoder.failure)
    }

    /// The [`Unavailable`] a reported failure is; `None` for an ordinary error.
    fn unavailable_in(reported: &Reported) -> Option<&Unavailable> {
        reported.error.downcast_ref()
    }

    #[test]
    fn antigravity_stream_preserves_deltas_tools_and_final_usage() {
        let out = decode_all(
            OutputFormat::Antigravity,
            &[
                r#"{"event":"init","init":{"model":"gemini-4-hydrogen-medium"}}"#,
                r#"{"event":"step_update","step_update":{"step_index":4,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"parameters":{"CommandLine":"veecut ops --json"}}}}"#,
                r#"{"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"tool","tool_name":"run_command","duration_seconds":0.07,"tool_info":{"name":"run_command","output":"{\"applied\":[{}]}"}}}"#,
                r#"{"event":"step_update","step_update":{"step_index":5,"state":"ACTIVE","step_type":"agent_response","text_delta":"Captions "}}"#,
                r#"{"event":"step_update","step_update":{"step_index":5,"state":"DONE","step_type":"agent_response","text_delta":"updated.\n","usage":{"input_tokens":10302,"output_tokens":582,"thinking_tokens":551,"cache_read_tokens":8113,"total_tokens":10884}}}"#,
                r#"{"event":"result","result":{"status":"SUCCESS","response":"Captions updated.\n","num_turns":1,"usage":{"input_tokens":10418,"output_tokens":589,"thinking_tokens":551,"cache_read_tokens":8113,"total_tokens":11007}}}"#,
            ],
        );
        let labels = out
            .iter()
            .filter_map(|event| match event {
                Output::Step {
                    kind: StepKind::Edit,
                    label,
                    ok,
                    ..
                } => Some((label.as_str(), *ok)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            labels,
            [
                ("Running veecut ops", None),
                ("Ran veecut ops, 1 change", Some(true))
            ]
        );
        let answer: String = out
            .iter()
            .filter_map(|event| match event {
                Output::Answer(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(answer, "Captions updated.\n");
        let usage = last_usage(&out);
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.cached_tokens),
            (2305, 589, 8113)
        );
        assert_eq!(usage.total_tokens(), 11007);
        assert_eq!(usage.turns, Some(1));
        assert!(usage.summary(7.0).contains("free plan quota"));
    }

    #[test]
    fn claude_tool_use_results_and_todo_write_make_a_live_feed() {
        let out = decode_all(
            OutputFormat::Claude,
            &[
                r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"todo1","name":"TodoWrite","input":{"todos":[{"content":"Read captions","status":"completed","activeForm":"Reading captions"},{"content":"Check the result","status":"in_progress","activeForm":"Checking the result"}]}},{"type":"tool_use","id":"read1","name":"Read","input":{"file_path":"projects/edit/transcript.json"}},{"type":"tool_use","id":"frame1","name":"Read","input":{"file_path":"projects/edit/.cache/frame.png"}}]}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"read1","content":[{"type":"text","text":"Caption transcript"}]},{"type":"tool_result","tool_use_id":"frame1","content":[{"type":"text","text":"File not found"}],"is_error":true}]}}"#,
                r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"frame2","name":"Read","input":{"file_path":"projects/edit/.cache/check.png"}}]}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"frame2","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"sample"}}]}]}}"#,
            ],
        );
        assert!(out.contains(&Output::Plan(vec![
            PlanItem {
                text: "Read captions".into(),
                state: PlanState::Done
            },
            PlanItem {
                text: "Check the result".into(),
                state: PlanState::InProgress
            },
        ])));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Read, label, start: Some(_), end: None, ok: None, .. }
                if id == "read1" && label == "Reading the transcript"
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, label, start: Some(start), end: Some(end), ok: Some(true), .. }
                if id == "read1" && label == "Read the transcript" && end >= start
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Frame, detail, ok: Some(false), .. }
                if id == "frame1" && detail.starts_with("File not found\n\n")
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Frame, label, detail, ok: Some(true), .. }
                if id == "frame2" && label == "Looked at a frame" && !detail.contains("sample")
        )));
    }

    #[test]
    fn opencode_reports_tool_duration_exit_and_todos() {
        let out = decode_all(
            OutputFormat::OpenCode,
            &[
                r#"{"type":"tool_use","timestamp":1793200001000,"sessionID":"ses_1","part":{"id":"prt_todo","type":"tool","tool":"todowrite","state":{"status":"completed","input":{"todos":[{"content":"Check captions","status":"pending","priority":"high"}]},"output":"[]","time":{"start":1793200000900,"end":1793200001000}}}}"#,
                r#"{"type":"tool_use","timestamp":1793200002250,"sessionID":"ses_1","part":{"id":"prt_bash","type":"tool","tool":"bash","state":{"status":"completed","input":{"command":"veecut ops --file edits.json"},"output":"Error: clip was not found","metadata":{"exit":1},"time":{"start":1793200001000,"end":1793200002250}}}}"#,
            ],
        );
        assert!(out.contains(&Output::Plan(vec![PlanItem {
            text: "Check captions".into(),
            state: PlanState::Pending
        },])));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Edit, detail, start: Some(start), end: Some(end), ok: Some(false), .. }
                if id == "prt_bash" && detail.starts_with("Error: clip was not found\n\n")
                    && end.duration_since(*start) == Duration::from_millis(1250)
        )));
    }

    #[test]
    fn codex_reports_command_and_updated_checklist() {
        let out = decode_all(
            OutputFormat::Codex,
            &[
                r#"{"type":"item.started","item":{"id":"item_1","type":"todo_list","items":[{"text":"Apply edits","completed":false}]}}"#,
                r#"{"type":"item.started","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc 'veecut ops --json --file edits.json'","aggregated_output":"","exit_code":null,"status":"in_progress"}}"#,
                r#"{"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc 'veecut ops --json --file edits.json'","aggregated_output":"{\"applied\":[{},{},{}]}","exit_code":0,"status":"completed"}}"#,
                r#"{"type":"item.updated","item":{"id":"item_1","type":"todo_list","items":[{"text":"Apply edits","completed":true}]}}"#,
                r#"{"type":"item.completed","item":{"id":"item_3","type":"error","message":"Could not reconnect"}}"#,
            ],
        );
        assert!(out.contains(&Output::Plan(vec![PlanItem {
            text: "Apply edits".into(),
            state: PlanState::Pending
        },])));
        assert!(out.contains(&Output::Plan(vec![PlanItem {
            text: "Apply edits".into(),
            state: PlanState::Done
        },])));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Edit, label, start: Some(start), end: Some(end), ok: Some(true), .. }
                if id == "item_2" && label == "Ran veecut ops, 3 changes" && end >= start
        )));
        assert!(out.iter().any(|event| matches!(
            event,
            Output::Step { id, kind: StepKind::Error, detail, ok: Some(false), .. }
                if id == "item_3" && detail == "Could not reconnect"
        )));
    }

    #[test]
    fn render_activity_tracks_overlapping_cli_tools_until_the_last_result() {
        let output = decode_all(
            OutputFormat::Codex,
            &[
                r#"{"type":"item.started","item":{"id":"a","type":"command_execution","command":"veecut render --draft"}}"#,
                r#"{"type":"item.started","item":{"id":"b","type":"command_execution","command":"/bin/sh -c 'veecut render --final'"}}"#,
                r#"{"type":"item.started","item":{"id":"c","type":"command_execution","command":"echo 'veecut render'"}}"#,
                r#"{"type":"item.completed","item":{"id":"a","type":"command_execution"}}"#,
                r#"{"type":"item.completed","item":{"id":"b","type":"command_execution"}}"#,
            ],
        );
        assert_eq!(
            output
                .into_iter()
                .filter(|event| matches!(event, Output::Rendering(_)))
                .collect::<Vec<_>>(),
            [Output::Rendering(true), Output::Rendering(false)],
        );
    }

    #[test]
    fn codex_tool_records_and_noise_are_not_assistant_answers() {
        let records = [
            r#"{"type":"thread.started","thread_id":"thread-1"}"#,
            r#"{"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"veecut status --json","aggregated_output":"{\"duration\":124.5}","exit_code":0,"status":"completed"}}"#,
            "hook output before final answer",
            r#"{"type":"item.completed","item":{"id":"item_2","type":"agent_message","text":"Captions are bigger. Review them in Studio."}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":1200,"cached_input_tokens":1000,"output_tokens":20}}"#,
        ];
        let output = decode_all(OutputFormat::Codex, &records);
        assert_eq!(output.len(), 7);
        assert!(matches!(&output[2], Output::Step { id, .. } if id == "item_1"));
        assert_eq!(
            output[4],
            Output::Answer("Captions are bigger. Review them in Studio.".into())
        );
        assert!(
            [0, 1, 3, 5]
                .into_iter()
                .all(|i| matches!(output[i], Output::Log(_)))
        );
        // Codex counts cached tokens inside input_tokens; the total counts them once.
        let usage = last_usage(&output);
        assert_eq!(
            usage,
            Usage {
                input_tokens: 200,
                output_tokens: 20,
                cached_tokens: 1000,
                cost_usd: None,
                turns: Some(1),
                // Codex's stream sums the turn; the first request is read from its session file.
                first_request_input_tokens: None,
                ..Usage::default()
            }
        );
        assert_eq!(usage.total_tokens(), 1220);
        let mut stderr = Vec::new();
        Decoder::new(OutputFormat::Codex)
            .decode(Stream::Stderr, records[3].into(), &mut |o| stderr.push(o));
        assert!(matches!(stderr.as_slice(), [Output::Log(_)]));
    }

    #[test]
    fn opencode_text_parts_survive_tool_output_and_malformed_records() {
        let records = [
            r#"{"type":"tool_use","timestamp":1793200000000,"sessionID":"ses_1","part":{"type":"tool","tool":"veecut_ops","state":{"status":"completed","output":"{\"ok\":true}"}}}"#,
            "{broken json",
            r#"{"type":"text","timestamp":1793200000001,"sessionID":"ses_1","part":{"id":"prt_1","type":"text","text":"Applied the note."}}"#,
            r#"{"type":"step_finish","part":{"type":"step-finish","reason":"stop","cost":0}}"#,
        ];
        let output = decode_all(OutputFormat::OpenCode, &records);
        assert!(matches!(output[0], Output::Log(_)));
        assert!(matches!(output[1], Output::Log(_)));
        assert_eq!(output[2], Output::Answer("Applied the note.".into()));
        assert!(matches!(output[3], Output::Log(_)));
        // A free step: cost reported as zero, no tokens in the record.
        let usage = last_usage(&output);
        assert_eq!(usage.cost_usd, Some(0.0));
        assert_eq!(usage.turns, Some(1));
    }

    #[test]
    fn opencode_steps_add_up_run_by_run() {
        let records = [
            r#"{"type":"step_finish","part":{"type":"step-finish","cost":0,"tokens":{"input":100,"output":10,"reasoning":5,"cache":{"read":50,"write":0}}}}"#,
            r#"{"type":"step_finish","part":{"type":"step-finish","cost":0.25,"tokens":{"input":20,"output":3,"reasoning":0,"cache":{"read":70,"write":5}}}}"#,
        ];
        let output = decode_all(OutputFormat::OpenCode, &records);
        let snapshots: Vec<_> = output
            .iter()
            .filter_map(|o| match o {
                Output::Usage(usage) => Some(usage.total_tokens()),
                _ => None,
            })
            .collect();
        assert_eq!(snapshots, [165, 263]);
        assert_eq!(
            last_usage(&output),
            Usage {
                input_tokens: 120,
                output_tokens: 18,
                cached_tokens: 125,
                cost_usd: Some(0.25),
                turns: Some(2),
                // The first step only: 100 fresh + 50 read + 0 written.
                first_request_input_tokens: Some(150),
                ..Usage::default()
            }
        );
    }

    #[test]
    fn claude_stream_json_gives_answers_and_usage_that_survives_a_stop() {
        let init = r#"{"type":"system","subtype":"init","session_id":"s1","tools":["Bash"]}"#;
        let text = r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"Working."}],"usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":30,"output_tokens":5}},"parent_tool_use_id":null}"#;
        // The same message id again (one event per content block) with its final output count.
        let tool = r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","name":"Bash","input":{}}],"usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":30,"output_tokens":8}},"parent_tool_use_id":null}"#;
        let sub = r#"{"type":"assistant","message":{"id":"s9","role":"assistant","content":[{"type":"text","text":"subagent chatter"}],"usage":{"input_tokens":1,"output_tokens":1}},"parent_tool_use_id":"toolu_1"}"#;
        let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.2,"num_turns":2,"usage":{"input_tokens":15,"cache_creation_input_tokens":20,"cache_read_input_tokens":80,"output_tokens":20}}"#;

        let output = decode_all(OutputFormat::Claude, &[init, text, tool, sub]);
        assert!(matches!(output[0], Output::Log(_)));
        assert_eq!(output[1], Output::Answer("Working.".into()));
        // A stop here still has the tokens spent so far, counted once per message.
        assert_eq!(
            output[2],
            Output::Usage(Usage {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: 50,
                first_request_input_tokens: Some(60),
                ..Usage::default()
            })
        );
        assert!(matches!(output[3], Output::Log(_)));
        assert_eq!(last_usage(&output[..5]).output_tokens, 8);
        assert!(
            matches!(output[5], Output::Log(_)),
            "subagent text is a log"
        );
        assert_eq!(last_usage(&output).output_tokens, 9);

        let output = decode_all(OutputFormat::Claude, &[text, tool, result]);
        assert_eq!(
            last_usage(&output),
            Usage {
                input_tokens: 15,
                output_tokens: 20,
                cached_tokens: 100,
                cost_usd: Some(0.2),
                turns: Some(2),
                // The first message: 10 fresh + 20 written + 30 read.
                first_request_input_tokens: Some(60),
                ..Usage::default()
            }
        );
    }

    #[test]
    fn claude_result_counts_subagents_through_model_usage() {
        let result = r#"{"type":"result","subtype":"success","total_cost_usd":1.5,"num_turns":9,"usage":{"input_tokens":1,"output_tokens":1},"modelUsage":{"claude-opus-5-5":{"inputTokens":7,"outputTokens":3,"cacheReadInputTokens":10,"cacheCreationInputTokens":2,"costUSD":1.0},"claude-haiku-5-5":{"inputTokens":1,"outputTokens":2,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0.5}}}"#;
        let usage = last_usage(&decode_all(OutputFormat::Claude, &[result]));
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.cached_tokens),
            (8, 5, 12)
        );
        assert_eq!(usage.cost_usd, Some(1.5));
    }

    #[test]
    fn plain_stdout_is_reply_without_json_guessing_and_stderr_is_log() {
        for line in [
            "Applied the note.",
            r#"{"type":"text","part":{"text":"literal JSON"}}"#,
            r#"{"type":"item.started","item":{"type":"command_execution","id":"item_1","command":"veecut ops"}}"#,
        ] {
            assert_eq!(
                decode_all(OutputFormat::Plain, &[line]),
                [Output::Answer(line.into())]
            );
            let mut out = Vec::new();
            Decoder::new(OutputFormat::Plain)
                .decode(Stream::Stderr, line.into(), &mut |o| out.push(o));
            assert_eq!(out, [Output::Log(line.into())]);
        }
    }

    #[test]
    fn first_request_tokens_come_from_the_first_request_only() {
        let first =
            |format, lines: &[&str]| last_usage_of(format, lines).first_request_input_tokens;
        let step = |input: u64, read: u64| {
            format!(
                r#"{{"type":"step_finish","part":{{"cost":0,"tokens":{{"input":{input},"output":3,"reasoning":0,"cache":{{"read":{read},"write":10}}}}}}}}"#
            )
        };
        let (one, two) = (step(100, 40), step(500, 400));
        assert_eq!(
            first(OutputFormat::OpenCode, &[one.as_str(), two.as_str()]),
            Some(100 + 40 + 10)
        );

        // Claude: the first main-thread message, cache read and written counted once; a later
        // message, a subagent message and the final result do not replace it.
        let main = |id: &str, input: u64, read: u64, parent: &str| {
            format!(
                r#"{{"type":"assistant","parent_tool_use_id":{parent},"message":{{"id":"{id}","content":[],"usage":{{"input_tokens":{input},"cache_creation_input_tokens":7,"cache_read_input_tokens":{read},"output_tokens":2}}}}}}"#
            )
        };
        let result = r#"{"type":"result","usage":{"input_tokens":900,"output_tokens":9},"total_cost_usd":0.1,"num_turns":2}"#;
        let (side, a, b) = (
            main("s", 5, 5, r#""toolu_1""#),
            main("a", 20, 1000, "null"),
            main("b", 30, 5000, "null"),
        );
        assert_eq!(
            first(
                OutputFormat::Claude,
                &[side.as_str(), a.as_str(), b.as_str(), result]
            ),
            Some(20 + 1000 + 7)
        );
        assert_eq!(first(OutputFormat::Claude, &[result]), None);
        assert_eq!(
            first(
                OutputFormat::Codex,
                &[
                    r#"{"type":"turn.completed","usage":{"input_tokens":900,"cached_input_tokens":100,"output_tokens":9}}"#
                ]
            ),
            None
        );
        assert_eq!(Usage::default().first_request_input_tokens, None);
        assert!(
            !serde_json::to_string(&Usage::default())
                .unwrap()
                .contains("first_request")
        );
    }

    /// The running usage after every line, decoded as stdout.
    fn last_usage_of(format: OutputFormat, lines: &[&str]) -> Usage {
        let mut decoder = Decoder::new(format);
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |_| {});
        }
        decoder.usage
    }

    #[test]
    fn claude_signed_out_is_unavailable_and_its_synthetic_reply_stays_a_log() {
        let synthetic = r#"{"type":"assistant","error":"authentication_failed","parent_tool_use_id":null,"session_id":"s1","message":{"id":"m0","model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"Not logged in · Please run /login"}]}}"#;
        let result = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login","terminal_reason":"api_error","api_error_status":null,"num_turns":1,"total_cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0}}"#;
        let (out, failure) = decode_failure(OutputFormat::Claude, None, &[synthetic, result]);
        assert!(
            !out.iter().any(|o| matches!(o, Output::Answer(_))),
            "{out:?}"
        );
        // The result's usage still counts.
        assert_eq!(last_usage(&out).turns, Some(1));
        let failure = failure.expect("a failure");
        assert!(failure.terminal);
        let signed_out = unavailable_in(&failure).expect("an Unavailable");
        assert_eq!(
            (signed_out.agent, signed_out.kind),
            (AgentKind::Claude, FailureKind::SignedOut)
        );
        assert!(signed_out.message.starts_with(
            "Claude Code is not signed in, or its saved sign-in was rejected. Run `veecut connect claude --login`. VeeCut runs Claude without your user settings"
        ));
        assert!(
            signed_out
                .message
                .ends_with("Claude Code said: Not logged in · Please run /login")
        );

        // A limit by its code or by the result's own words; any other error stays ordinary.
        let failed = |lines: &[&str]| {
            let (_, failure) = decode_failure(OutputFormat::Claude, None, lines);
            failure.expect("a failure")
        };
        let kind = |reported: &Reported| unavailable_in(reported).map(|failure| failure.kind);
        let limited = r#"{"type":"assistant","error":"rate_limit","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"API Error: Rate limit reached"}]}}"#;
        let ended = r#"{"type":"result","is_error":true,"result":"API Error"}"#;
        assert_eq!(kind(&failed(&[limited, ended])), Some(FailureKind::Limit));
        let credit = r#"{"type":"result","is_error":true,"result":"Credit balance is too low"}"#;
        assert_eq!(kind(&failed(&[credit])), Some(FailureKind::Limit));
        let other = failed(&[r#"{"type":"result","is_error":true,"result":"Prompt is too long"}"#]);
        assert_eq!(kind(&other), None);
        assert_eq!(
            other.error.to_string(),
            "Claude Code said: Prompt is too long"
        );
    }

    #[test]
    fn codex_signed_out_comes_from_turn_failed_not_from_its_reconnect_noise() {
        let reconnects: Vec<String> = (1..=5)
            .map(|n| format!(r#"{{"type":"error","message":"Reconnecting... {n}/5 (unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses)"}}"#))
            .collect();
        let mut lines = vec![
            r#"{"type":"thread.started","thread_id":"t1"}"#,
            r#"{"type":"turn.started"}"#,
        ];
        lines.extend(reconnects.iter().map(String::as_str));
        let (_, failure) = decode_failure(OutputFormat::Codex, None, &lines);
        assert!(failure.is_none(), "reconnects are progress, not failures");
        lines.push(r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses"}}"#);
        let (out, failure) = decode_failure(OutputFormat::Codex, None, &lines);
        assert!(out.iter().all(|o| matches!(o, Output::Log(_))), "{out:?}");
        let failure = failure.expect("a failure");
        assert!(failure.terminal);
        let signed_out = unavailable_in(&failure).expect("an Unavailable");
        assert_eq!(
            (signed_out.agent, signed_out.kind),
            (AgentKind::Codex, FailureKind::SignedOut)
        );
        assert!(signed_out.message.starts_with(
            "Codex is not signed in, or its saved sign-in was rejected. Run `veecut connect codex --login`. Codex said: unexpected status 401 Unauthorized"
        ));

        // A used-up plan and a missing model come from the same field.
        let failed = |message: &str| {
            let line =
                serde_json::json!({ "type": "turn.failed", "error": { "message": message } });
            let line = line.to_string();
            let (_, failure) = decode_failure(OutputFormat::Codex, Some("gpt-5.6-sol"), &[&line]);
            unavailable_in(&failure.expect("a failure")).cloned()
        };
        let limit =
            failed("You've hit your usage limit. Upgrade to Pro or try again later.").unwrap();
        assert_eq!(limit.kind, FailureKind::Limit);
        assert!(limit.message.starts_with(
            "Codex has hit a usage or rate limit. Use another agent or wait for the limit to reset. Codex said: You've hit"
        ));
        let quota = failed("Quota exceeded. Check your plan and billing details.");
        assert_eq!(quota.map(|failure| failure.kind), Some(FailureKind::Limit));
        let model = failed("The model `gpt-9` does not exist.").unwrap();
        assert_eq!(model.kind, FailureKind::ModelUnavailable);
        assert!(
            model
                .message
                .starts_with("Codex cannot use the model gpt-5.6-sol. Pick another model")
        );
        assert_eq!(failed("stream disconnected before completion"), None);
    }

    #[test]
    fn opencode_rejected_credentials_and_rate_limits_come_from_its_error_events() {
        let event = |status: u16, message: &str| {
            format!(
                r#"{{"type":"error","timestamp":1793200000000,"sessionID":"ses_1","error":{{"name":"APIError","data":{{"message":"{message}","statusCode":{status},"isRetryable":false,"responseBody":"Unauthorized"}}}}}}"#
            )
        };
        let failed = |line: &str| {
            let model = Some(OPENCODE_DEFAULT_MODEL);
            let (_, failure) = decode_failure(OutputFormat::OpenCode, model, &[line]);
            failure.expect("a failure")
        };
        let rejected = failed(&event(401, "Invalid credential"));
        // An error event fails the run only if OpenCode then exits non-zero.
        assert!(!rejected.terminal);
        let signed_out = unavailable_in(&rejected).expect("an Unavailable");
        assert_eq!(
            (signed_out.agent, signed_out.kind),
            (AgentKind::OpenCode, FailureKind::SignedOut)
        );
        assert_eq!(
            signed_out.message,
            "OpenCode is not signed in, or its saved sign-in was rejected. Run `veecut connect opencode --login`. OpenCode said: Invalid credential"
        );
        let limited = failed(&event(429, "Too Many Requests"));
        let limit = unavailable_in(&limited).expect("an Unavailable");
        assert_eq!(limit.kind, FailureKind::Limit);
        assert!(limit.message.ends_with("OpenCode said: Too Many Requests"));
        let missing = failed(
            r#"{"type":"error","error":{"name":"ProviderModelNotFoundError","data":{"providerID":"opencode","modelID":"gone"}}}"#,
        );
        let model = unavailable_in(&missing).expect("an Unavailable");
        assert_eq!(model.kind, FailureKind::ModelUnavailable);
        assert!(model.message.starts_with(
            "OpenCode cannot use the model opencode/hy4-flash-free. Pick another model or agent."
        ));
        let other = failed(
            r#"{"type":"error","error":{"name":"UnknownError","data":{"message":"socket hang up"}}}"#,
        );
        assert!(unavailable_in(&other).is_none());
        assert_eq!(other.error.to_string(), "OpenCode said: socket hang up");
    }

    #[test]
    fn antigravity_denied_actions_fail_the_run_and_name_the_refused_command() {
        let lines = [
            r#"{"event":"init","init":{"model":"gemini-4-hydrogen-medium"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"uname -s"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ERROR","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"uname -s"},"error":{"type":"TOOL_ERROR","message":"permission check failed for unsandboxed \"uname -s\": user denied permission to run command:\nuname -s\n"}}}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"Bash"}],"num_turns":1}}"#,
        ];
        let jetski = "jetski: no output produced — a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied.";
        let mut decoder = Decoder::new(OutputFormat::Antigravity);
        let mut out = Vec::new();
        decoder.decode(Stream::Stderr, jetski.into(), &mut |o| out.push(o));
        for line in lines {
            decoder.decode(Stream::Stdout, line.into(), &mut |o| out.push(o));
        }
        // The refused step is a finished, failed step.
        assert!(out.iter().any(|o| matches!(
            o,
            Output::Step { id, end: Some(_), ok: Some(false), detail, .. }
                if id == "2" && detail.starts_with("permission check failed")
        )));
        assert!(!decoder.antigravity_denied_veecut);
        let failure = decoder.failure.expect("a failure");
        assert!(failure.terminal);
        assert!(unavailable_in(&failure).is_none());
        assert_eq!(
            failure.error.to_string(),
            "Antigravity CLI was not allowed to run `uname -s`. In VeeCut runs it may run `veecut` commands, each on its own, and what your own Antigravity rules allow."
        );
        // Without a refused step it names a shell action; a bare success stays a success.
        let (_, failure) = decode_failure(OutputFormat::Antigravity, None, &[lines[3]]);
        let failure = failure.expect("a failure").error.to_string();
        assert!(failure.contains("was denied a shell action"), "{failure}");
        let success = r#"{"event":"result","result":{"status":"SUCCESS"}}"#;
        assert!(
            decode_failure(OutputFormat::Antigravity, None, &[success])
                .1
                .is_none()
        );
        // A failed result is signed out or limited by its own error text.
        let ended = |error: &str| {
            let line = serde_json::json!({ "event": "result", "result": { "status": "ERROR", "error": error } });
            let line = line.to_string();
            let (_, failure) = decode_failure(OutputFormat::Antigravity, None, &[&line]);
            unavailable_in(&failure.expect("a failure")).map(|failure| failure.kind)
        };
        assert_eq!(
            ended("RESOURCE_EXHAUSTED: You have exhausted your capacity on this model."),
            Some(FailureKind::Limit)
        );
        assert_eq!(
            ended("Authentication required. Please sign in."),
            Some(FailureKind::SignedOut)
        );
        assert_eq!(ended("invalid model selection"), None);
    }

    #[test]
    fn antigravity_final_result_decides_over_an_earlier_sign_in_line() {
        let decoded = |lines: &[&str]| {
            let mut decoder = Decoder::new(OutputFormat::Antigravity);
            let auth = "Error: Authentication required. Please sign in.";
            decoder.decode(Stream::Stderr, auth.into(), &mut |_| {});
            for line in lines {
                decoder.decode(Stream::Stdout, (*line).into(), &mut |_| {});
            }
            decoder.failure
        };
        // Without a result, the stderr line still fails the run as signed out.
        let alone = decoded(&[]).expect("a failure");
        assert!(alone.terminal);
        let kind = unavailable_in(&alone).map(|failure| failure.kind);
        assert_eq!(kind, Some(FailureKind::SignedOut));
        // A later SUCCESS is a success, not a reason to switch agents.
        let success = r#"{"event":"result","result":{"status":"SUCCESS","response":"Done."}}"#;
        assert!(decoded(&[success]).is_none());
        // A denied action outranks the status and its quota error, and stays an ordinary error.
        let both = r#"{"event":"result","result":{"status":"ERROR","error":"RESOURCE_EXHAUSTED: quota exceeded","denied_actions":[{"action":"command","display_name":"Bash"}]}}"#;
        let denial = decoded(&[both]).expect("a failure");
        assert!(denial.terminal);
        assert!(unavailable_in(&denial).is_none());
        let message = denial.error.to_string();
        assert!(message.contains("was denied a shell action"), "{message}");
    }

    #[test]
    fn quoted_limit_words_in_replies_and_tool_output_are_no_failure() {
        let cases: [(OutputFormat, &[&str]); 4] = [
            (
                OutputFormat::Claude,
                &[
                    r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"text","text":"You've hit your limit means a rate limit: usage limit reached."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"veecut status"}}]}}"#,
                    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"Not logged in · Please run /login. Credit balance is too low.","is_error":true}]}}"#,
                    r#"{"type":"result","subtype":"success","is_error":false,"result":"Rate limit explained.","num_turns":2}"#,
                ],
            ),
            (
                OutputFormat::Codex,
                &[
                    r#"{"type":"error","message":"Reconnecting... 1/5 (429 Too Many Requests: usage limit)"}"#,
                    r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"veecut status","aggregated_output":"401 Unauthorized, quota exceeded","exit_code":1,"status":"failed"}}"#,
                    r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"You've hit your usage limit, Codex says."}}"#,
                    r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#,
                ],
            ),
            (
                OutputFormat::OpenCode,
                &[
                    r#"{"type":"text","part":{"text":"statusCode 429: Too Many Requests. Invalid credential."}}"#,
                    r#"{"type":"tool_use","part":{"id":"p1","tool":"bash","state":{"status":"completed","input":{"command":"veecut status"},"output":"401 Unauthorized"}}}"#,
                ],
            ),
            (
                OutputFormat::Antigravity,
                &[
                    r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"RESOURCE_EXHAUSTED quota 429 rate limit "}}"#,
                    r#"{"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"veecut status"},"output":"permission check failed: quota exhausted"}}}"#,
                    r#"{"event":"result","result":{"status":"SUCCESS","response":"rate limit"}}"#,
                ],
            ),
        ];
        for (format, lines) in cases {
            let (out, failure) = decode_failure(format, None, lines);
            assert!(
                out.iter().any(|o| matches!(o, Output::Answer(_))),
                "{format:?}"
            );
            assert!(failure.is_none(), "{format:?}: {out:?}");
        }
    }
}
