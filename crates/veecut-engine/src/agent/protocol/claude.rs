//! Claude Code's `stream-json` events.

use std::collections::HashMap;
use std::time::Instant;

use super::{Common, Output, Stream, count, phrase_kind, stdout_json};
use crate::agent::decode::{describe_tool, emit_plan, result_text};
use crate::agent::{AgentKind, FailureKind, Usage};

/// What Claude alone keeps during a run.
#[derive(Default)]
pub(super) struct State {
    /// The latest usage per assistant message id, so a stopped run still counts.
    messages: HashMap<String, Usage>,
    /// The `result` event has set the final totals.
    done: bool,
    /// The kind its latest main-thread assistant-level `error` code names.
    error: Option<FailureKind>,
}

impl State {
    pub(super) fn decode(
        &mut self,
        common: &mut Common,
        stream: Stream,
        line: String,
        emit: &mut dyn FnMut(Output),
    ) {
        let Some(json) = stdout_json(stream, &line) else {
            return emit(Output::Log(line));
        };
        let reported = self.record(&mut common.usage, &json);
        self.note_failure(common, &json);
        let was_rendering = common.rendering();
        track_render(common, &json);
        // Subagent (sidechain) text stays in the log, and so does the synthetic message that
        // carries Claude's own error (a top-level `error`).
        let answer: Option<serde_json::Value> = if json["type"] == "assistant"
            && json["parent_tool_use_id"].is_null()
            && json["error"].is_null()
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
        } else {
            None
        };
        common.send_line(answer, line, reported, was_rendering, emit);
        activity(common, &json, emit);
    }

    /// Keeps a failure Claude reports: its main-thread assistant-level `error`, and an
    /// `is_error` result, which ends the run.
    fn note_failure(&mut self, common: &mut Common, event: &serde_json::Value) {
        match event["type"].as_str().unwrap_or_default() {
            "assistant" if event["parent_tool_use_id"].is_null() => {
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
                self.error = kind;
                let text = result_text(&event["message"]["content"]);
                let said = if text.trim().is_empty() { code } else { text };
                common.failure = Some(common.reported(AgentKind::Claude, kind, said, false));
            }
            "result" => {
                common.failure = (event["is_error"] == true).then(|| {
                    let said = event["result"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .or(event["subtype"].as_str())
                        .unwrap_or("an error");
                    let kind = self.error.or_else(|| claude_result_kind(said));
                    common.reported(AgentKind::Claude, kind, said, true)
                });
            }
            _ => {}
        }
    }

    /// Adds the usage `json` reports to `usage`; false when it reports none.
    fn record(&mut self, usage: &mut Usage, json: &serde_json::Value) -> bool {
        match json["type"].as_str().unwrap_or("") {
            "assistant" if !self.done => {
                let message = &json["message"];
                if json["parent_tool_use_id"].is_null()
                    && let Some(model) = message["model"].as_str()
                {
                    usage.model = Some(model.to_owned());
                }
                let Some(id) = message["id"]
                    .as_str()
                    .filter(|_| message["usage"].is_object())
                else {
                    return false;
                };
                self.messages
                    .insert(id.to_owned(), claude_usage(&message["usage"]));
                usage.input_tokens = self.messages.values().map(|u| u.input_tokens).sum();
                usage.output_tokens = self.messages.values().map(|u| u.output_tokens).sum();
                usage.cached_tokens = self.messages.values().map(|u| u.cached_tokens).sum();
                let first = claude_usage(&message["usage"]);
                if usage.first_request_input_tokens.is_none()
                    && json["parent_tool_use_id"].is_null()
                    && first.input_tokens + first.cached_tokens > 0
                {
                    usage.first_request_input_tokens =
                        Some(first.input_tokens + first.cached_tokens);
                }
            }
            "result" => {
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
                self.done = true;
            }
            _ => return false,
        }
        true
    }
}

/// Bash tool uses that run `veecut render`, until their results.
fn track_render(common: &mut Common, event: &serde_json::Value) {
    if !matches!(event["type"].as_str(), Some("assistant" | "user")) {
        return;
    }
    for block in event["message"]["content"].as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("tool_use") if block["name"] == "Bash" => {
                common.render_tool(&block["id"], &block["input"]["command"], true);
            }
            Some("tool_result") => {
                common.render_tool(&block["tool_use_id"], &serde_json::Value::Null, false);
            }
            _ => {}
        }
    }
}

/// Tool uses and their results as steps, and the main thread's `TodoWrite` lists as the plan.
fn activity(common: &mut Common, event: &serde_json::Value, emit: &mut dyn FnMut(Output)) {
    if !matches!(event["type"].as_str(), Some("assistant" | "user")) {
        return;
    }
    for block in event["message"]["content"].as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("tool_use") => {
                let (Some(id), Some(tool)) = (block["id"].as_str(), block["name"].as_str()) else {
                    continue;
                };
                if tool == "TodoWrite" && event["parent_tool_use_id"].is_null() {
                    emit_plan(&block["input"]["todos"], emit);
                }
                common.begin_step(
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
                let Some((start, step)) = common.pending_steps.remove(id) else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::protocol::tests::{decode_all, decode_failure, last_usage, unavailable_in};
    use crate::agent::protocol::{Protocol, Reported};
    use crate::agent::{PlanItem, PlanState, StepKind};

    #[test]
    fn claude_tool_use_results_and_todo_write_make_a_live_feed() {
        let out = decode_all(
            Protocol::Claude,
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
    fn claude_stream_json_gives_answers_and_usage_that_survives_a_stop() {
        let init = r#"{"type":"system","subtype":"init","session_id":"s1","tools":["Bash"]}"#;
        let text = r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"Working."}],"usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":30,"output_tokens":5}},"parent_tool_use_id":null}"#;
        // The same message id again (one event per content block) with its final output count.
        let tool = r#"{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","name":"Bash","input":{}}],"usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":30,"output_tokens":8}},"parent_tool_use_id":null}"#;
        let sub = r#"{"type":"assistant","message":{"id":"s9","role":"assistant","content":[{"type":"text","text":"subagent chatter"}],"usage":{"input_tokens":1,"output_tokens":1}},"parent_tool_use_id":"toolu_1"}"#;
        let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.2,"num_turns":2,"usage":{"input_tokens":15,"cache_creation_input_tokens":20,"cache_read_input_tokens":80,"output_tokens":20}}"#;

        let output = decode_all(Protocol::Claude, &[init, text, tool, sub]);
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

        let output = decode_all(Protocol::Claude, &[text, tool, result]);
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
        let usage = last_usage(&decode_all(Protocol::Claude, &[result]));
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.cached_tokens),
            (8, 5, 12)
        );
        assert_eq!(usage.cost_usd, Some(1.5));
    }

    #[test]
    fn claude_signed_out_is_unavailable_and_its_synthetic_reply_stays_a_log() {
        let synthetic = r#"{"type":"assistant","error":"authentication_failed","parent_tool_use_id":null,"session_id":"s1","message":{"id":"m0","model":"<synthetic>","role":"assistant","content":[{"type":"text","text":"Not logged in · Please run /login"}]}}"#;
        let result = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login","terminal_reason":"api_error","api_error_status":null,"num_turns":1,"total_cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0}}"#;
        let (out, failure) = decode_failure(Protocol::Claude, None, &[synthetic, result]);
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
            "Claude is not signed in, or its saved sign-in was rejected. Run `veecut connect claude --login`. VeeCut runs Claude without your user settings"
        ));
        assert!(
            signed_out
                .message
                .ends_with("Claude said: Not logged in · Please run /login")
        );

        // A limit by its code or by the result's own words; any other error stays ordinary.
        let failed = |lines: &[&str]| {
            let (_, failure) = decode_failure(Protocol::Claude, None, lines);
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
        assert_eq!(other.error.to_string(), "Claude said: Prompt is too long");
    }
}
