//! Codex's `exec --json` events, and the session file that holds the size of its first request.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{Common, Output, Stream, count, phrase_kind, stdout_json};
use crate::agent::decode::{
    StepDescription, StepKind, command_error, describe_command, describe_tool, describe_veecut,
    emit_plan, result_text,
};
use crate::agent::{AgentKind, FailureKind, Usage};

/// What Codex alone keeps during a run.
pub(super) struct State {
    /// The thread id from `thread.started`.
    thread: Option<String>,
    /// The local date the run started, the first its session file may be filed under.
    started: chrono::NaiveDate,
}

impl State {
    pub(super) fn new() -> Self {
        State {
            thread: None,
            started: chrono::Local::now().date_naive(),
        }
    }

    pub(super) fn decode(
        &mut self,
        common: &mut Common,
        stream: Stream,
        line: String,
        emit: &mut dyn FnMut(Output),
    ) {
        let Some(mut json) = stdout_json(stream, &line) else {
            // `codex exec` announces this whenever its standard input is not a terminal, even
            // with the prompt on the command line. It tells the reader nothing.
            if line.trim() == "Reading additional input from stdin..." {
                return;
            }
            return emit(Output::Log(line));
        };
        let reported = self.record(&mut common.usage, &json);
        note_failure(common, &json);
        let was_rendering = common.rendering();
        track_render(common, &json);
        let answer = if json["type"] == "item.completed" && json["item"]["type"] == "agent_message"
        {
            json.pointer_mut("/item/text").map(serde_json::Value::take)
        } else {
            None
        };
        common.send_line(answer, line, reported, was_rendering, emit);
        activity(common, &json, emit);
    }

    /// Codex's JSON stream sums the turn's requests; the first request's size is only in the
    /// session file Codex keeps for the thread.
    pub(super) fn count_first_request(&self, common: &mut Common, emit: &mut dyn FnMut(Output)) {
        if let Some(thread) = &self.thread
            && let Some(dir) = codex_sessions_dir()
            && let Some(first) = codex_first_request(
                &dir,
                thread,
                [self.started, chrono::Local::now().date_naive()],
            )
        {
            common.usage.first_request_input_tokens = Some(first);
            emit(Output::Usage(common.usage.clone()));
        }
    }

    /// Adds the usage `json` reports to `usage`; false when it reports none.
    fn record(&mut self, usage: &mut Usage, json: &serde_json::Value) -> bool {
        match json["type"].as_str().unwrap_or("") {
            "thread.started" => {
                // The native session file for this thread holds the first request's size.
                self.thread = json["thread_id"].as_str().map(str::to_owned);
                false
            }
            "turn.completed" => {
                // Codex counts cached tokens inside input_tokens.
                let reported = &json["usage"];
                let cached = count(&reported["cached_input_tokens"]);
                usage.input_tokens += count(&reported["input_tokens"]).saturating_sub(cached);
                usage.output_tokens += count(&reported["output_tokens"]);
                usage.cached_tokens += cached;
                *usage.turns.get_or_insert(0) += 1;
                true
            }
            _ => false,
        }
    }
}

/// Keeps the failure in Codex's `turn.failed`, which ends the run. Its `error` events only
/// report reconnects.
fn note_failure(common: &mut Common, event: &serde_json::Value) {
    if event["type"] == "turn.failed" {
        let said = event["error"]["message"]
            .as_str()
            .unwrap_or("the turn failed");
        let kind = codex_failure_kind(said);
        common.failure = Some(common.reported(AgentKind::Codex, kind, said, true));
    }
}

/// Command executions that run `veecut render`, until they complete.
fn track_render(common: &mut Common, event: &serde_json::Value) {
    let event_type = event["type"].as_str().unwrap_or_default();
    if matches!(event_type, "item.started" | "item.completed")
        && event["item"]["type"] == "command_execution"
    {
        let item = &event["item"];
        common.render_tool(&item["id"], &item["command"], event_type == "item.started");
    }
}

/// Items as steps, and the todo list as the plan.
fn activity(common: &mut Common, event: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
    let event_type = event["type"].as_str().unwrap_or_default();
    if !matches!(
        event_type,
        "item.started" | "item.updated" | "item.completed"
    ) {
        return;
    }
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
            common.begin_step(id, step, now, emit);
        }
    } else if event_type == "item.completed" {
        let (start, step) = match common.pending_steps.remove(id) {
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

/// `$CODEX_HOME/sessions` (`~/.codex/sessions` unless `CODEX_HOME` is set), where Codex writes
/// one `rollout-<time>-<thread id>.jsonl` per thread under `YYYY/MM/DD`.
fn codex_sessions_dir() -> Option<PathBuf> {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))?;
    Some(home.join("sessions"))
}

/// The prompt size of the first model request in the Codex session file for `thread`: the
/// first `token_count` event's `last_token_usage.input_tokens`, which already includes the
/// cached tokens. Only that number is read from the file. `days` are the local dates the run
/// may have been filed under (start and end, in case it crossed midnight).
fn codex_first_request(sessions: &Path, thread: &str, days: [chrono::NaiveDate; 2]) -> Option<u64> {
    use chrono::Datelike;
    let suffix = format!("-{thread}.jsonl");
    let file = days.iter().enumerate().find_map(|(i, day)| {
        if i == 1 && days[0] == days[1] {
            return None;
        }
        let dir = sessions
            .join(format!("{:04}", day.year()))
            .join(format!("{:02}", day.month()))
            .join(format!("{:02}", day.day()));
        std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            (name.starts_with("rollout-") && name.ends_with(&suffix)).then(|| entry.path())
        })
    })?;
    BufReader::new(std::fs::File::open(file).ok()?)
        .lines()
        .map_while(Result::ok)
        // The file also holds the conversation; skip every line that is not a token count
        // before parsing it.
        .filter(|line| line.contains("\"token_count\""))
        .find_map(|line| {
            let json: serde_json::Value = serde_json::from_str(&line).ok()?;
            (json["payload"]["type"] == "token_count")
                .then(|| json["payload"]["info"]["last_token_usage"]["input_tokens"].as_u64())?
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::protocol::tests::{decode_all, decode_failure, last_usage, unavailable_in};
    use crate::agent::protocol::{Decoder, Protocol};
    use crate::agent::{PlanItem, PlanState};

    #[test]
    fn codex_reports_command_and_updated_checklist() {
        let out = decode_all(
            Protocol::Codex,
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
            Protocol::Codex,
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
        let output = decode_all(Protocol::Codex, &records);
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
        Decoder::new(Protocol::Codex)
            .decode(Stream::Stderr, records[3].into(), &mut |o| stderr.push(o));
        assert!(matches!(stderr.as_slice(), [Output::Log(_)]));
        let mut notice = Vec::new();
        Decoder::new(Protocol::Codex).decode(
            Stream::Stderr,
            "Reading additional input from stdin...".into(),
            &mut |o| notice.push(o),
        );
        assert!(notice.is_empty());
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
        let (_, failure) = decode_failure(Protocol::Codex, None, &lines);
        assert!(failure.is_none(), "reconnects are progress, not failures");
        lines.push(r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses"}}"#);
        let (out, failure) = decode_failure(Protocol::Codex, None, &lines);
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
            let (_, failure) = decode_failure(Protocol::Codex, Some("gpt-5.6-sol"), &[&line]);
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
    fn codex_first_request_is_read_from_its_own_session_file_only() {
        use chrono::NaiveDate;
        let tmp = tempfile::tempdir().unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();
        let other = NaiveDate::from_ymd_opt(2026, 10, 28).unwrap();
        let dir = tmp.path().join("2026/10/29");
        std::fs::create_dir_all(&dir).unwrap();
        let rollout = |input: u64, last: u64| {
            [
                r#"{"type":"session_meta","payload":{"id":"t1"}}"#.to_string(),
                // Rate-limit-only event before any request: no info yet.
                r#"{"type":"event_msg","payload":{"type":"token_count","info":null}}"#.into(),
                format!(
                    r#"{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input}}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":6528}}}}}}}}"#
                ),
                format!(
                    r#"{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{last}}},"last_token_usage":{{"input_tokens":{last}}}}}}}}}"#
                ),
            ]
            .join("\n")
        };
        std::fs::write(
            dir.join("rollout-2026-10-29T01-36-15-thread-a.jsonl"),
            rollout(37_301, 80_487),
        )
        .unwrap();
        std::fs::write(
            dir.join("rollout-2026-10-29T01-40-00-thread-b.jsonl"),
            rollout(11, 22),
        )
        .unwrap();
        let find = |thread, days| codex_first_request(tmp.path(), thread, days);
        assert_eq!(find("thread-a", [day, day]), Some(37_301));
        assert_eq!(find("thread-b", [other, day]), Some(11));
        assert_eq!(find("thread-c", [day, day]), None);
        assert_eq!(find("thread-a", [other, other]), None);

        let mut decoder = Decoder::new(Protocol::Codex);
        decoder.decode(
            Stream::Stdout,
            r#"{"type":"thread.started","thread_id":"thread-a"}"#.into(),
            &mut |_| {},
        );
        let super::super::State::Codex(codex) = &decoder.state else {
            unreachable!("a Codex decoder")
        };
        assert_eq!(codex.thread.as_deref(), Some("thread-a"));
    }
}
