//! OpenCode's `run --format json` events, and the two failures that end its attempt at once.

use std::time::{Duration, Instant};

use super::{Common, Output, Stream, count, stdout_json};
use crate::agent::decode::{command_error, describe_tool, emit_plan, result_text};
use crate::agent::{AgentKind, FailureKind, Unavailable, Usage};

/// What OpenCode alone keeps during a run.
#[derive(Default)]
pub(super) struct State {
    /// The failure with which a line ended the attempt (see [`State::ends_attempt`]).
    ended: Option<Unavailable>,
}

impl State {
    pub(super) fn decode(
        &mut self,
        common: &mut Common,
        stream: Stream,
        line: String,
        emit: &mut dyn FnMut(Output),
    ) {
        let Some(mut json) = stdout_json(stream, &line) else {
            return emit(Output::Log(line));
        };
        let reported = record(&mut common.usage, &json);
        note_failure(common, &json);
        let was_rendering = common.rendering();
        track_render(common, &json);
        let answer = if json["type"] == "text" {
            json.pointer_mut("/part/text").map(serde_json::Value::take)
        } else {
            None
        };
        common.send_line(answer, line, reported, was_rendering, emit);
        activity(common, &json, emit);
    }

    /// Whether `line`, read before it is decoded, ends the attempt at once (see
    /// [`known_failure`], whose message names the run's model). Only the first such line does;
    /// [`State::take_failure`] returns its failure. The default command runs with `--print-logs
    /// --log-level ERROR`, so provider errors reach stderr, where this catches them.
    pub(super) fn ends_attempt(&mut self, common: &Common, line: &str) -> bool {
        if self.ended.is_some() {
            return false;
        }
        let Some(model) = common.model.as_deref() else {
            return false;
        };
        self.ended = known_failure(common.agent.unwrap_or(AgentKind::OpenCode), line, model);
        self.ended.is_some()
    }

    pub(super) fn take_failure(&mut self) -> Option<Unavailable> {
        self.ended.take()
    }
}

/// The failure for a line in which OpenCode reports that the free allowance is used up or the
/// model is unavailable. Only OpenCode's own `error` events and lines that are not JSON objects
/// (its stderr log) count, on either stream, so a reply, tool record or log record that merely
/// quotes the words does not end the attempt.
fn known_failure(agent: AgentKind, line: &str, model: &str) -> Option<Unavailable> {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(line)
        && json.is_object()
        && json["type"] != "error"
    {
        return None;
    }
    let label = agent.label();
    let line = line.to_ascii_lowercase();
    if line.contains("free usage limit reached") || line.contains("freeusagelimiterror") {
        Some(Unavailable::new(
            agent,
            FailureKind::Limit,
            format!(
                "{label}'s free allowance is used up. It can take a day or more to come back; pick another agent or model."
            ),
        ))
    } else if line.contains("model is unavailable") {
        Some(Unavailable::new(
            agent,
            FailureKind::ModelUnavailable,
            format!("{label} says the model {model} is unavailable. Pick another model or agent."),
        ))
    } else {
        None
    }
}

/// Adds the usage a `step_finish` reports to `usage`; false for any other event.
fn record(usage: &mut Usage, json: &serde_json::Value) -> bool {
    if json["type"] != "step_finish" {
        return false;
    }
    let tokens = &json["part"]["tokens"];
    usage.input_tokens += count(&tokens["input"]);
    usage.output_tokens += count(&tokens["output"]) + count(&tokens["reasoning"]);
    usage.cached_tokens += count(&tokens["cache"]["read"]) + count(&tokens["cache"]["write"]);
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
    true
}

/// Keeps the failure in OpenCode's `error` events. It fails the run only if OpenCode then exits
/// non-zero.
fn note_failure(common: &mut Common, event: &serde_json::Value) {
    if event["type"] != "error" {
        return;
    }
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
    common.failure = Some(common.reported(AgentKind::OpenCode, kind, said, false));
}

/// Bash tool calls that run `veecut render`, until they complete or fail.
fn track_render(common: &mut Common, event: &serde_json::Value) {
    if event["type"] == "tool_use" && event["part"]["tool"] == "bash" {
        let part = &event["part"];
        let state = &part["state"];
        match state["status"].as_str() {
            Some("running") => common.render_tool(&part["id"], &state["input"]["command"], true),
            Some("completed" | "error") => {
                common.render_tool(&part["id"], &serde_json::Value::Null, false);
            }
            _ => {}
        }
    }
}

/// Tool calls as steps, and a completed `todowrite` as the plan.
fn activity(common: &mut Common, event: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
    if event["type"] != "tool_use" {
        return;
    }
    let part = &event["part"];
    let state = &part["state"];
    let (Some(tool), Some(status)) = (part["tool"].as_str(), state["status"].as_str()) else {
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
            common.begin_step(id, describe_tool(tool, &state["input"]), now, emit);
        }
        "completed" | "error" => {
            let exit = if tool == "bash" {
                state["metadata"].get("exit")
            } else {
                None
            };
            let ok = status == "completed" && exit.is_none_or(|code| code.as_i64() == Some(0));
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
                fallback = command_error(exit.and_then(serde_json::Value::as_i64), status);
                result = &fallback;
            }
            let (start, step) = match common.pending_steps.remove(id) {
                Some((observed, step)) => (start.or(Some(observed)), step),
                None => (start, describe_tool(tool, &state["input"])),
            };
            emit(step.output(id.into(), start, Some(now), Some(ok), result));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::protocol::Protocol;
    #[cfg(unix)]
    use crate::agent::protocol::tests::drive_sh;
    use crate::agent::protocol::tests::{decode_all, decode_failure, last_usage, unavailable_in};
    use crate::agent::{OPENCODE_DEFAULT_MODEL, PlanItem, PlanState, StepKind};
    #[cfg(unix)]
    use crate::agent::{Outcome, Stop, drive, process::Spawn};
    #[cfg(unix)]
    use std::path::Path;

    /// [`known_failure`] for OpenCode itself.
    fn opencode_failure(line: &str, model: &str) -> Option<Unavailable> {
        known_failure(AgentKind::OpenCode, line, model)
    }

    #[test]
    fn opencode_reports_tool_duration_exit_and_todos() {
        let out = decode_all(
            Protocol::OpenCode,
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
    fn opencode_text_parts_survive_tool_output_and_malformed_records() {
        let records = [
            r#"{"type":"tool_use","timestamp":1793200000000,"sessionID":"ses_1","part":{"type":"tool","tool":"veecut_ops","state":{"status":"completed","output":"{\"ok\":true}"}}}"#,
            "{broken json",
            r#"{"type":"text","timestamp":1793200000001,"sessionID":"ses_1","part":{"id":"prt_1","type":"text","text":"Applied the note."}}"#,
            r#"{"type":"step_finish","part":{"type":"step-finish","reason":"stop","cost":0}}"#,
        ];
        let output = decode_all(Protocol::OpenCode, &records);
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
        let output = decode_all(Protocol::OpenCode, &records);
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
    fn opencode_rejected_credentials_and_rate_limits_come_from_its_error_events() {
        let event = |status: u16, message: &str| {
            format!(
                r#"{{"type":"error","timestamp":1793200000000,"sessionID":"ses_1","error":{{"name":"APIError","data":{{"message":"{message}","statusCode":{status},"isRetryable":false,"responseBody":"Unauthorized"}}}}}}"#
            )
        };
        let failed = |line: &str| {
            let model = Some(OPENCODE_DEFAULT_MODEL);
            let (_, failure) = decode_failure(Protocol::OpenCode, model, &[line]);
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
    fn only_opencode_errors_and_plain_lines_count_not_quoted_text() {
        let m = OPENCODE_DEFAULT_MODEL;
        let text =
            r#"{"type":"text","part":{"text":"The Free usage limit reached message means..."}}"#;
        let tool = r#"{"type":"tool_use","part":{"state":{"output":"FreeUsageLimitError"}}}"#;
        let error = r#"{"type":"error","error":{"name":"FreeUsageLimitError"}}"#;
        assert_eq!(opencode_failure(text, m), None);
        assert_eq!(opencode_failure(tool, m), None);
        assert!(opencode_failure(error, m).is_some());
        assert!(opencode_failure("Free usage limit reached", m).is_some());
        // A JSON record that is not OpenCode's `error` event never counts, on stderr either.
        let record = r#"{"level":"error","message":"FreeUsageLimitError"}"#;
        assert_eq!(opencode_failure(record, m), None);
        assert_eq!(opencode_failure("all good", m), None);
    }

    #[test]
    fn the_two_known_failures_are_unavailable_with_their_kinds() {
        let free = opencode_failure("Error: FreeUsageLimitError", "m").unwrap();
        assert_eq!(
            (free.agent, free.kind),
            (AgentKind::OpenCode, FailureKind::Limit)
        );
        let gone = opencode_failure("Model is unavailable", "opencode/beam-free");
        assert_eq!(
            gone.map(|failure| failure.kind),
            Some(FailureKind::ModelUnavailable)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_run_environment_reaches_the_agent_and_stderr_error_logs_stop_opencode() {
        let tmp = tempfile::tempdir().unwrap();
        let args = ["-c".to_string(), r#"echo "$LEAN_PROBE""#.to_string()];
        let env = [("LEAN_PROBE", "on".to_string())];
        let spawn = Spawn {
            program: Path::new("/bin/sh"),
            args: &args,
            root: tmp.path(),
            env: &env,
        };
        let mut seen = Vec::new();
        drive(
            &spawn,
            &Stop::default(),
            Protocol::Plain,
            None,
            None,
            &mut |output| seen.push(output),
        )
        .unwrap();
        assert_eq!(seen, [Output::Answer("on".into())]);

        // `--print-logs --log-level ERROR` puts OpenCode's private error log on stderr.
        let error = drive_sh(
            tmp.path(),
            r#"echo 'ERROR 2026-10-29T01:00:00 +12ms service=llm providerID=opencode error=FreeUsageLimitError: Free usage limit reached' >&2; sleep 300"#,
            Protocol::OpenCode,
            Some(OPENCODE_DEFAULT_MODEL),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(error.to_string().contains("free allowance is used up"));
    }

    #[cfg(unix)]
    #[test]
    fn opencode_free_limit_stops_the_run_and_keeps_earlier_usage() {
        let tmp = tempfile::tempdir().unwrap();
        let script = r#"echo '{"type":"step_finish","part":{"cost":0,"tokens":{"input":5,"output":2,"reasoning":0,"cache":{"read":0,"write":0}}}}'; echo 'Error: FreeUsageLimitError' >&2; sleep 300"#;
        let mut seen = Vec::new();
        let started = Instant::now();
        let error = drive_sh(
            tmp.path(),
            script,
            Protocol::OpenCode,
            Some(OPENCODE_DEFAULT_MODEL),
            &mut |output| seen.push(output),
        )
        .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the run was not stopped"
        );
        assert_eq!(
            error.to_string(),
            "OpenCode's free allowance is used up. It can take a day or more to come back; pick another agent or model."
        );
        assert!(
            seen.iter()
                .any(|o| matches!(o, Output::Usage(u) if u.total_tokens() == 7))
        );
        assert!(seen.contains(&Output::Log("Error: FreeUsageLimitError".into())));

        // The same text from a custom command (no OpenCode watch) is only output.
        let outcome = drive_sh(
            tmp.path(),
            "echo 'Free usage limit reached'",
            Protocol::Plain,
            None,
            &mut |_| {},
        )
        .unwrap();
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
    }

    #[cfg(unix)]
    #[test]
    fn opencode_unavailable_model_stops_the_run_with_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let error = drive_sh(
            tmp.path(),
            r#"echo '{"type":"error","error":{"data":{"message":"Model is unavailable"}}}'; sleep 300"#,
            Protocol::OpenCode,
            Some("opencode/big-pickle"),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "OpenCode says the model opencode/big-pickle is unavailable. Pick another model or agent."
        );
    }
}
