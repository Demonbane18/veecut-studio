//! Agent output protocols. Each protocol module decodes its CLI's lines into [`Output`], keeps
//! the run's usage and reads the failures the CLI reports in its own events; [`Decoder`] holds
//! what they share and ends every attempt the same way.

mod acp;
mod antigravity;
mod claude;
mod codex;
mod opencode;
mod plain;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use anyhow::{Result, anyhow};

use super::decode::{Output, StepDescription, is_render_command};
use super::process::{Stop, Stream};
use super::{AgentKind, FailureKind, Outcome, Unavailable, Usage, capped};

/// How a CLI writes its output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Protocol {
    Plain,
    Codex,
    OpenCode,
    Claude,
    Antigravity,
    Acp,
}

/// Turns an agent's output lines into [`Output`] and keeps the run's running usage.
pub(super) struct Decoder {
    pub(super) common: Common,
    state: State,
}

/// What every protocol keeps during a run.
#[derive(Default)]
pub(super) struct Common {
    /// The agent that runs, named in failures; `None` names the agent each protocol was written
    /// for.
    pub(super) agent: Option<AgentKind>,
    /// The model the default command runs with, named in failure messages.
    pub(super) model: Option<String>,
    usage: Usage,
    /// A failure the CLI reported in its own error events or fields. Assistant text and tool
    /// output are never read, so a reply that quotes "rate limit" cannot fail a run or switch
    /// agents.
    failure: Option<Reported>,
    render_tools: HashSet<String>,
    pending_steps: HashMap<String, (Instant, StepDescription)>,
}

/// What one protocol alone keeps during a run.
enum State {
    Plain(plain::State),
    Codex(codex::State),
    OpenCode(opencode::State),
    Claude(claude::State),
    Antigravity(antigravity::State),
    Acp(Box<acp::State>),
}

/// A failure the CLI reported in its own error events or fields, and whether it came from the
/// event that ends the run, which makes it fail even a zero exit.
struct Reported {
    error: anyhow::Error,
    terminal: bool,
}

impl Decoder {
    pub(super) fn new(protocol: Protocol) -> Self {
        let state = match protocol {
            Protocol::Plain => State::Plain(plain::State),
            Protocol::Codex => State::Codex(codex::State::new()),
            Protocol::OpenCode => State::OpenCode(opencode::State::default()),
            Protocol::Claude => State::Claude(claude::State::default()),
            Protocol::Antigravity => State::Antigravity(antigravity::State::default()),
            Protocol::Acp => State::Acp(Box::default()),
        };
        Decoder {
            common: Common::default(),
            state,
        }
    }

    pub(super) fn start_acp(
        &mut self,
        root: &std::path::Path,
        veecut: &std::path::Path,
        prompt: &str,
    ) {
        if let State::Acp(state) = &mut self.state {
            state.start(root, veecut, prompt);
        }
    }

    /// Only ACP opens stdin. Its first message is sent after the process is registered.
    pub(super) fn opening(&mut self) -> Option<String> {
        match &mut self.state {
            State::Acp(state) if !state.outgoing.is_empty() => {
                Some(state.outgoing.remove(0).to_string())
            }
            _ => None,
        }
    }

    pub(super) fn flush(&mut self, stop: &Stop) -> Result<()> {
        if let State::Acp(state) = &mut self.state {
            if let Some(cancel) = state.cancel.take() {
                stop.on_stop(cancel.to_string());
            }
            for message in state.outgoing.drain(..) {
                stop.write(message.to_string())?;
            }
            if state.done {
                stop.end_attempt();
            }
        }
        Ok(())
    }

    /// Sends what `line` means: its answer or else the line as a log, then the running usage
    /// when the line reported any.
    pub(super) fn decode(&mut self, stream: Stream, line: String, emit: &mut dyn FnMut(Output)) {
        let common = &mut self.common;
        match &mut self.state {
            State::Plain(state) => {
                // Gemini CLI prints no event stream; its sign-in and quota errors arrive as
                // stderr text. They fail the run only with a non-zero exit (not terminal).
                if stream == Stream::Stderr
                    && common.agent == Some(AgentKind::Gemini)
                    && common.failure.is_none()
                    && let Some(kind) = phrase_kind(
                        &line.to_lowercase(),
                        &[
                            "please set an auth method",
                            "gemini_api_key",
                            "login required",
                        ],
                        &["quota exceeded", "resource_exhausted", "429"],
                    )
                {
                    common.failure =
                        Some(common.reported(AgentKind::Gemini, Some(kind), &line, false));
                }
                state.decode(stream, line, emit)
            }
            State::Codex(state) => state.decode(common, stream, line, emit),
            State::OpenCode(state) => state.decode(common, stream, line, emit),
            State::Claude(state) => state.decode(common, stream, line, emit),
            State::Antigravity(state) => state.decode(common, stream, line, emit),
            State::Acp(state) => state.decode(common, stream, line, emit),
        }
    }

    /// [`Decoder::decode`] while the CLI runs. A line in which OpenCode says it cannot go on
    /// ends the attempt once the line and its usage went out, and [`Decoder::finish`] returns
    /// its failure. Only that attempt ends: the caller's [`Stop`] stays free for a fallback
    /// agent.
    pub(super) fn line(
        &mut self,
        stream: Stream,
        line: String,
        stop: &Stop,
        emit: &mut dyn FnMut(Output),
    ) {
        let ended = match &mut self.state {
            State::OpenCode(opencode) => opencode.ends_attempt(&self.common, &line),
            _ => false,
        };
        self.decode(stream, line, emit);
        if ended {
            stop.end_attempt();
        }
    }

    /// How the attempt ended, once the CLI exited with `outcome`.
    pub(super) fn finish(
        mut self,
        outcome: Result<Outcome>,
        stop: &Stop,
        emit: &mut dyn FnMut(Output),
    ) -> Result<Outcome> {
        // Codex's first request counts even when the caller stopped the run.
        if let State::Codex(codex) = &self.state {
            codex.count_first_request(&mut self.common, emit);
        }
        // The caller's stop wins, then a failure that ended the attempt, then the exit status.
        if stop.is_stopped() {
            return Ok(Outcome::Stopped);
        }
        if let State::Acp(state) = &self.state {
            state.refusal()?;
            if let Some(reported) = self.common.failure.take() {
                return Err(reported.error);
            }
            state.finish()?;
            // ACP servers wait for another turn rather than exiting. The prompt response is
            // the result; ending that server's process group must not turn success into a kill.
            return Ok(Outcome::Finished(std::process::ExitStatus::default()));
        }
        if let State::OpenCode(opencode) = &mut self.state
            && let Some(failure) = opencode.take_failure()
        {
            return Err(failure.into());
        }
        let Outcome::Finished(status) = outcome? else {
            return Ok(Outcome::Stopped);
        };
        if let State::Antigravity(antigravity) = &self.state {
            antigravity.veecut_refusal()?;
        }
        match self.common.failure {
            // From the CLI's final event it fails even a zero exit; any other only a non-zero one.
            Some(reported) if reported.terminal || !status.success() => Err(reported.error),
            _ => Ok(Outcome::Finished(status)),
        }
    }
}

impl Common {
    fn rendering(&self) -> bool {
        !self.render_tools.is_empty()
    }

    /// Sends `answer` when it is text, else `line` as a log; then the running usage when the
    /// line `reported` any, and [`Output::Rendering`] when rendering changed since
    /// `was_rendering`.
    fn send_line(
        &self,
        answer: Option<serde_json::Value>,
        line: String,
        reported: bool,
        was_rendering: bool,
        emit: &mut dyn FnMut(Output),
    ) {
        emit(match answer {
            Some(serde_json::Value::String(text)) => Output::Answer(text),
            _ => Output::Log(line),
        });
        if reported {
            emit(Output::Usage(self.usage.clone()));
        }
        self.send_rendering(was_rendering, emit);
    }

    fn send_rendering(&self, was_rendering: bool, emit: &mut dyn FnMut(Output)) {
        let rendering = self.rendering();
        if rendering != was_rendering {
            emit(Output::Rendering(rendering));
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

    /// Notes that tool `id` started `command`, or finished.
    ///
    /// ponytail: only explicit VeeCut render commands and reported tool lifecycles. A CLI
    /// without tool-start events still gets the normal timeout; don't infer work from prose.
    fn render_tool(&mut self, id: &serde_json::Value, command: &serde_json::Value, started: bool) {
        if let Some(id) = id.as_str() {
            if started {
                if command.as_str().is_some_and(is_render_command) {
                    self.render_tools.insert(id.to_owned());
                }
            } else {
                self.render_tools.remove(id);
            }
        }
    }

    /// `said`, the CLI's own words, as the run's error: [`Unavailable`] when `kind` is known,
    /// else an ordinary error that names who said it, [`Common::agent`] or else `owner`, the
    /// agent the protocol was written for.
    fn reported(
        &self,
        owner: AgentKind,
        kind: Option<FailureKind>,
        said: &str,
        terminal: bool,
    ) -> Reported {
        let agent = self.agent.unwrap_or(owner);
        let error: anyhow::Error = match kind {
            Some(kind) => Unavailable::reported(agent, kind, self.model.as_deref(), said).into(),
            None => anyhow!(capped(format!("{} said: {}", agent.label(), said.trim()))),
        };
        Reported { error, terminal }
    }
}

/// The JSON a stdout line holds; `None` for stderr lines and other text, which go out as logs.
fn stdout_json(stream: Stream, line: &str) -> Option<serde_json::Value> {
    if stream == Stream::Stderr {
        return None;
    }
    serde_json::from_str(line).ok()
}

fn count(value: &serde_json::Value) -> u64 {
    value.as_u64().unwrap_or(0)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::agent::{drive, process::Spawn};
    #[cfg(unix)]
    use std::path::Path;

    #[test]
    fn acp_refusals_win_over_later_errors_and_stop_still_wins() {
        let decode = || {
            let mut decoder = Decoder::new(Protocol::Acp);
            decoder.start_acp(
                std::path::Path::new("/workspace"),
                std::path::Path::new("/bin/veecut"),
                "edit",
            );
            for line in [
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
                r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
                r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"toolCallId":"tool","kind":"execute","rawInput":{"command":"rm -rf build"}},"options":[{"optionId":"no","kind":"reject_once"}]}}"#,
                r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Permission denied"}}"#,
            ] {
                decoder.decode(Stream::Stdout, line.into(), &mut |_| {});
            }
            decoder
        };
        let done = || Ok(Outcome::Finished(std::process::ExitStatus::default()));
        let error = decode()
            .finish(done(), &Stop::default(), &mut |_| {})
            .unwrap_err();
        assert!(error.to_string().contains("rm -rf build"));
        assert!(error.downcast_ref::<Unavailable>().is_none());
        let stop = Stop::default();
        stop.stop();
        assert!(matches!(
            decode().finish(done(), &stop, &mut |_| {}).unwrap(),
            Outcome::Stopped
        ));
    }

    #[test]
    fn gemini_sign_in_and_quota_errors_on_stderr_say_what_to_do() {
        let failure = |line: &str| {
            let mut decoder = Decoder::new(Protocol::Plain);
            decoder.common.agent = Some(AgentKind::Gemini);
            decoder.decode(Stream::Stderr, line.into(), &mut |_| {});
            decoder.common.failure.map(|reported| {
                let kind = unavailable_in(&reported).map(|u| u.kind);
                (kind, reported.error.to_string())
            })
        };
        let (kind, message) = failure("Please set an Auth method in your /Users/x/.gemini/settings.json or specify one of the following environment variables before running: GEMINI_API_KEY").unwrap();
        assert_eq!(kind, Some(FailureKind::SignedOut));
        assert!(
            message.contains("veecut connect gemini --login"),
            "{message}"
        );
        assert_eq!(
            failure("Quota exceeded for quota metric").unwrap().0,
            Some(FailureKind::Limit)
        );
        // Other stderr text, and the same words from another agent's plain command, are logs.
        assert!(failure("Loaded cached credentials.").is_none());
        let mut other = Decoder::new(Protocol::Plain);
        other.decode(
            Stream::Stderr,
            "Please set an Auth method".into(),
            &mut |_| {},
        );
        assert!(other.common.failure.is_none());
    }

    /// Decodes every line as stdout, in order.
    pub(super) fn decode_all(format: Protocol, lines: &[&str]) -> Vec<Output> {
        let mut decoder = Decoder::new(format);
        let mut out = Vec::new();
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |o| out.push(o));
        }
        out
    }

    pub(super) fn last_usage(out: &[Output]) -> Usage {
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
    pub(super) fn decode_failure(
        format: Protocol,
        model: Option<&str>,
        lines: &[&str],
    ) -> (Vec<Output>, Option<Reported>) {
        let mut decoder = Decoder::new(format);
        decoder.common.model = model.map(str::to_owned);
        let mut out = Vec::new();
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |o| out.push(o));
        }
        (out, decoder.common.failure)
    }

    /// The [`Unavailable`] a reported failure is; `None` for an ordinary error.
    pub(super) fn unavailable_in(reported: &Reported) -> Option<&Unavailable> {
        reported.error.downcast_ref()
    }

    #[cfg(unix)]
    pub(super) fn drive_sh(
        root: &Path,
        script: &str,
        format: Protocol,
        opencode_model: Option<&str>,
        on_output: &mut dyn FnMut(Output),
    ) -> Result<Outcome> {
        let args = ["-c".to_string(), script.to_string()];
        let spawn = Spawn {
            program: Path::new("/bin/sh"),
            args: &args,
            root,
            env: &[],
        };
        drive(
            &spawn,
            &Stop::default(),
            format,
            opencode_model,
            None,
            on_output,
        )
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
            first(Protocol::OpenCode, &[one.as_str(), two.as_str()]),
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
                Protocol::Claude,
                &[side.as_str(), a.as_str(), b.as_str(), result]
            ),
            Some(20 + 1000 + 7)
        );
        assert_eq!(first(Protocol::Claude, &[result]), None);
        assert_eq!(
            first(
                Protocol::Codex,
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
    fn last_usage_of(format: Protocol, lines: &[&str]) -> Usage {
        let mut decoder = Decoder::new(format);
        for line in lines {
            decoder.decode(Stream::Stdout, (*line).into(), &mut |_| {});
        }
        decoder.common.usage
    }

    #[test]
    fn quoted_limit_words_in_replies_and_tool_output_are_no_failure() {
        let cases: [(Protocol, &[&str]); 4] = [
            (
                Protocol::Claude,
                &[
                    r#"{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m1","content":[{"type":"text","text":"You've hit your limit means a rate limit: usage limit reached."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"veecut status"}}]}}"#,
                    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"Not logged in · Please run /login. Credit balance is too low.","is_error":true}]}}"#,
                    r#"{"type":"result","subtype":"success","is_error":false,"result":"Rate limit explained.","num_turns":2}"#,
                ],
            ),
            (
                Protocol::Codex,
                &[
                    r#"{"type":"error","message":"Reconnecting... 1/5 (429 Too Many Requests: usage limit)"}"#,
                    r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"veecut status","aggregated_output":"401 Unauthorized, quota exceeded","exit_code":1,"status":"failed"}}"#,
                    r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"You've hit your usage limit, Codex says."}}"#,
                    r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#,
                ],
            ),
            (
                Protocol::OpenCode,
                &[
                    r#"{"type":"text","part":{"text":"statusCode 429: Too Many Requests. Invalid credential."}}"#,
                    r#"{"type":"tool_use","part":{"id":"p1","tool":"bash","state":{"status":"completed","input":{"command":"veecut status"},"output":"401 Unauthorized"}}}"#,
                ],
            ),
            (
                Protocol::Antigravity,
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

    #[cfg(unix)]
    #[test]
    fn a_reported_failure_counts_after_the_final_event_or_a_non_zero_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |format, line: &str, exit: u8| {
            let script = format!("echo '{line}'; exit {exit}");
            drive_sh(
                tmp.path(),
                &script,
                format,
                Some("vendor/model"),
                &mut |_| {},
            )
        };
        let kind = |result: Result<Outcome>| {
            let error = result.unwrap_err();
            error
                .downcast_ref::<Unavailable>()
                .map(|failure| failure.kind)
        };
        let succeeded = |result: Result<Outcome>| match result.unwrap() {
            Outcome::Finished(status) => status.success(),
            Outcome::Stopped => panic!("the run was stopped"),
        };
        // OpenCode's error events count once OpenCode exits non-zero.
        let opencode = r#"{"type":"error","error":{"name":"APIError","data":{"message":"Invalid credential","statusCode":401}}}"#;
        assert_eq!(
            kind(run(Protocol::OpenCode, opencode, 1)),
            Some(FailureKind::SignedOut)
        );
        assert!(succeeded(run(Protocol::OpenCode, opencode, 0)));
        // The CLI's final event fails even a zero exit.
        let claude = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login","num_turns":1}"#;
        assert_eq!(
            kind(run(Protocol::Claude, claude, 0)),
            Some(FailureKind::SignedOut)
        );
        let codex = r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized: Missing bearer or basic authentication in header"}}"#;
        assert_eq!(
            kind(run(Protocol::Codex, codex, 0)),
            Some(FailureKind::SignedOut)
        );
        let antigravity = r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"Bash"}]}}"#;
        assert_eq!(kind(run(Protocol::Antigravity, antigravity, 0)), None);
        // Without a recognised failure, a non-zero exit stays the exit status.
        let reconnect = r#"{"type":"error","message":"Reconnecting... 1/5 (unexpected status 401 Unauthorized)"}"#;
        assert!(!succeeded(run(Protocol::Codex, reconnect, 1)));
    }
}
