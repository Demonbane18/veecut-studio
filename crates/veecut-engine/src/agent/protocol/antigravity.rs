//! Antigravity CLI's `stream-json` events, and the stderr lines that say it refused a command or
//! needs a sign-in.

use std::time::{Duration, Instant};

use anyhow::anyhow;

use super::{Common, Output, Reported, Stream, count, stdout_json};
use crate::agent::antigravity::signed_out;
use crate::agent::decode::{StepKind, describe_command, describe_tool, result_text};
use crate::agent::{
    ANTIGRAVITY_ALLOW_FIX, ANTIGRAVITY_HYDROGEN, AgentKind, FailureKind, Unavailable, capped,
};

/// What Antigravity alone keeps during a run.
#[derive(Default)]
pub(super) struct State {
    sent_answer: bool,
    /// A stderr line said the CLI refused a `veecut` command.
    denied_veecut: bool,
    /// Command lines its permission check refused, from its failed tool steps.
    denied: Vec<String>,
}

impl State {
    pub(super) fn decode(
        &mut self,
        common: &mut Common,
        stream: Stream,
        line: String,
        emit: &mut dyn FnMut(Output),
    ) {
        let agent = common.agent.unwrap_or(AgentKind::Antigravity);
        if stream == Stream::Stderr {
            self.denied_veecut |= antigravity_veecut_denied(&line);
            if signed_out(&line) {
                let failure = Unavailable::reported(agent, FailureKind::SignedOut, None, &line);
                // As before, it fails the run whatever the exit code.
                common.failure = Some(Reported {
                    error: failure.into(),
                    terminal: true,
                });
            }
        }
        let Some(mut event) = stdout_json(stream, &line) else {
            return emit(Output::Log(line));
        };
        let answer = match event["event"].as_str() {
            Some("init") => {
                common.usage.free_plan_quota = event["init"]["model"]
                    .as_str()
                    .is_some_and(|model| ANTIGRAVITY_HYDROGEN.contains(&model));
                None
            }
            Some("step_update") if event["step_update"]["step_type"] == "agent_response" => {
                event.pointer_mut("/step_update/text_delta")
            }
            Some("result") if !self.sent_answer && event["result"]["status"] == "SUCCESS" => {
                event.pointer_mut("/result/response")
            }
            _ => None,
        };
        if let Some(serde_json::Value::String(text)) = answer.map(serde_json::Value::take)
            && !text.is_empty()
        {
            self.sent_answer = true;
            emit(Output::Answer(text));
        } else {
            emit(Output::Log(line));
        }
        match event["event"].as_str() {
            Some("step_update") if event["step_update"]["step_type"] == "tool" => {
                self.step(common, &event["step_update"], emit);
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
                    let what = if self.denied.is_empty() {
                        "was denied a shell action".to_owned()
                    } else {
                        let commands: Vec<String> = self
                            .denied
                            .iter()
                            .map(|command| format!("`{command}`"))
                            .collect();
                        format!("was not allowed to run {}", commands.join(", "))
                    };
                    Some(anyhow!(capped(format!(
                        "{} {what}. In VeeCut runs it may run `veecut` commands, each on its own, and what your own Antigravity rules allow.",
                        agent.label()
                    ))))
                } else if let Some(status) = result["status"]
                    .as_str()
                    .filter(|status| *status != "SUCCESS")
                {
                    let error = result["error"].as_str().unwrap_or_default().trim();
                    let kind = if signed_out(error) {
                        Some(FailureKind::SignedOut)
                    } else if antigravity_limit(error) {
                        Some(FailureKind::Limit)
                    } else {
                        None
                    };
                    Some(match kind {
                        Some(kind) => Unavailable::reported(agent, kind, None, error).into(),
                        None if error.is_empty() => {
                            anyhow!("Antigravity ended with status {status}.")
                        }
                        None => anyhow!(error.to_owned()),
                    })
                } else {
                    None
                };
                common.failure = failure.map(|error| Reported {
                    error,
                    terminal: true,
                });
                let reported = &result["usage"];
                if reported.is_object() {
                    // Google's totals include cache reads in input and thinking in output.
                    let usage = &mut common.usage;
                    usage.cached_tokens = count(&reported["cache_read_tokens"]);
                    usage.input_tokens =
                        count(&reported["input_tokens"]).saturating_sub(usage.cached_tokens);
                    usage.output_tokens = count(&reported["output_tokens"]);
                    usage.turns = result["num_turns"].as_u64();
                    emit(Output::Usage(usage.clone()));
                }
            }
            _ => {}
        }
    }

    /// Fails a run that exited on its own when a stderr line said the CLI refused a `veecut`
    /// command, whatever its final event reported.
    pub(super) fn veecut_refusal(&self) -> anyhow::Result<()> {
        // ponytail: this and the "ended with status" message name Antigravity, not the running
        // agent, so their words stay as they were; use the agent's label once another agent
        // speaks this protocol.
        if self.denied_veecut {
            anyhow::bail!("Antigravity did not run a veecut command. {ANTIGRAVITY_ALLOW_FIX}");
        }
        Ok(())
    }

    fn step(
        &mut self,
        common: &mut Common,
        update: &serde_json::Value,
        emit: &mut dyn FnMut(Output),
    ) {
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
        let was_rendering = common.rendering();
        match update["state"].as_str() {
            Some("ACTIVE") if !common.pending_steps.contains_key(&id) => {
                let step = describe();
                // An ACTIVE event may announce the tool before supplying its command.
                if step.kind == StepKind::Command && info["parameters"].is_null() {
                    return;
                }
                let rendering = step.kind == StepKind::Render;
                common.begin_step(&id, step, now, emit);
                if rendering {
                    common.render_tools.insert(id);
                }
            }
            // ERROR is a finished step that failed.
            Some(state @ ("DONE" | "ERROR")) => {
                common.render_tools.remove(&id);
                let (observed, step) = common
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
                    if !command.is_empty() && !self.denied.contains(&command) {
                        self.denied.push(command);
                    }
                }
                emit(step.output(id, start, Some(now), Some(ok), result));
            }
            _ => {}
        }
        common.send_rendering(was_rendering, emit);
    }
}

/// Antigravity's own test for a used-up quota or a rate limit, on its `result.error`.
fn antigravity_limit(error: &str) -> bool {
    regex::Regex::new(r"(?i)resource_exhausted|quota|\b429\b|exhausted your capacity|rate.?limit")
        .is_ok_and(|regex| regex.is_match(error))
}

fn antigravity_veecut_denied(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    (line.contains("command") || line.contains("headless"))
        && (line.contains("denied")
            || line.contains("requires approval")
            || line.contains("requires confirmation")
            || line.contains("permission required"))
        && line
            .split(|c: char| c.is_whitespace() || "'\"`():,;=".contains(c))
            .any(|word| {
                matches!(
                    word.rsplit(['/', '\\']).next(),
                    Some("veecut" | "veecut.exe")
                )
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::agent::Outcome;
    #[cfg(unix)]
    use crate::agent::protocol::tests::drive_sh;
    use crate::agent::protocol::tests::{decode_all, decode_failure, last_usage, unavailable_in};
    use crate::agent::protocol::{Decoder, Protocol};

    #[test]
    fn antigravity_stream_preserves_deltas_tools_and_final_usage() {
        let out = decode_all(
            Protocol::Antigravity,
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
    fn antigravity_denied_actions_fail_the_run_and_name_the_refused_command() {
        let lines = [
            r#"{"event":"init","init":{"model":"gemini-4-hydrogen-medium"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"uname -s"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ERROR","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"uname -s"},"error":{"type":"TOOL_ERROR","message":"permission check failed for unsandboxed \"uname -s\": user denied permission to run command:\nuname -s\n"}}}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"Bash"}],"num_turns":1}}"#,
        ];
        let jetski = "jetski: no output produced — a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied.";
        let mut decoder = Decoder::new(Protocol::Antigravity);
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
        let super::super::State::Antigravity(antigravity) = &decoder.state else {
            unreachable!("an Antigravity decoder")
        };
        assert!(!antigravity.denied_veecut);
        let failure = decoder.common.failure.expect("a failure");
        assert!(failure.terminal);
        assert!(unavailable_in(&failure).is_none());
        assert_eq!(
            failure.error.to_string(),
            "Antigravity CLI was not allowed to run `uname -s`. In VeeCut runs it may run `veecut` commands, each on its own, and what your own Antigravity rules allow."
        );
        // Without a refused step it names a shell action; a bare success stays a success.
        let (_, failure) = decode_failure(Protocol::Antigravity, None, &[lines[3]]);
        let failure = failure.expect("a failure").error.to_string();
        assert!(failure.contains("was denied a shell action"), "{failure}");
        let success = r#"{"event":"result","result":{"status":"SUCCESS"}}"#;
        assert!(
            decode_failure(Protocol::Antigravity, None, &[success])
                .1
                .is_none()
        );
        // A failed result is signed out or limited by its own error text.
        let ended = |error: &str| {
            let line = serde_json::json!({ "event": "result", "result": { "status": "ERROR", "error": error } });
            let line = line.to_string();
            let (_, failure) = decode_failure(Protocol::Antigravity, None, &[&line]);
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
            let mut decoder = Decoder::new(Protocol::Antigravity);
            let auth = "Error: Authentication required. Please sign in.";
            decoder.decode(Stream::Stderr, auth.into(), &mut |_| {});
            for line in lines {
                decoder.decode(Stream::Stdout, (*line).into(), &mut |_| {});
            }
            decoder.common.failure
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

    #[cfg(unix)]
    #[test]
    fn antigravity_errors_and_soft_denials_reach_the_run_status() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |script| drive_sh(tmp.path(), script, Protocol::Antigravity, None, &mut |_| {});
        let error = run(r#"printf '%s\n' '{"event":"result","result":{"status":"ERROR","error":"invalid model selection"}}'; exit 1"#)
            .unwrap_err();
        assert!(error.to_string().contains("invalid model selection"));
        let denied = run(r#"printf '%s\n' 'Permission denied in headless mode for run_command: veecut ops. Add command(veecut) to permissions.allow.' >&2; printf '%s\n' '{"event":"result","result":{"status":"SUCCESS"}}'"#)
            .unwrap_err();
        assert!(denied.to_string().contains(ANTIGRAVITY_ALLOW_FIX));
        let other = run(r#"printf '%s\n' 'Permission denied in headless mode for run_command: git status.' >&2; printf '%s\n' '{"event":"result","result":{"status":"SUCCESS"}}'"#)
            .unwrap();
        assert!(matches!(other, Outcome::Finished(status) if status.success()));
    }
}
