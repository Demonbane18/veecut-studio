//! The client side of the Agent Client Protocol (ACP) v1: JSON-RPC 2.0 messages, one per line,
//! on the agent's stdin and stdout. A run sends `initialize`, then `session/new` with the
//! workspace and VeeCut's own MCP server, then `session/set_config_option` for a model or effort
//! the session does not have yet, then `session/prompt`, whose response ends it. The
//! agent's permission requests get the answer Claude's allowed tools would give; any other
//! request from the agent gets "method not found".

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::anyhow;
use serde_json::{Value, json};

use super::{Common, Output, Reported, Stream, count, stdout_json};
use crate::agent::decode::{StepDescription, StepKind, describe_tool, emit_plan, result_text};
use crate::agent::{AGENT_PROJECT_ENV, AGENT_RUN_ENV, AgentKind, FailureKind, Unavailable, capped};
use crate::config::names_keys;

/// How much of the end of its stderr, in characters, the error of an agent that stops early
/// can quote: as much as [`capped`] lets a message hold.
const STDERR_TAIL: usize = 600;

/// What VeeCut's MCP server is called in a Grok session.
const GROK_SERVER: &str = "veecut-app";

/// The result a refused tool call's step shows.
const REFUSED: &str = "VeeCut refused permission for this.";

/// The model and effort a session gets before the prompt goes out, for an agent that takes them
/// over ACP. Nothing set leaves both to the agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::agent) struct Setup {
    /// The model the person chose. The run fails when the session does not offer it.
    pub(in crate::agent) model: Option<String>,
    /// Instead of failing then, the run goes on with one of `free`.
    pub(in crate::agent) gives_way: bool,
    /// Without a chosen model: the first of these the session offers. The run fails when it
    /// offers none, so an agent never falls back to a model that costs money.
    pub(in crate::agent) free: &'static [&'static str],
    /// Left out when the model does not offer it.
    pub(in crate::agent) effort: Option<String>,
    /// The project the run is about, which the MCP server is told.
    pub(in crate::agent) project: Option<PathBuf>,
    /// The agent may also run programs and write files; [`crate::agent::free_hand`] holds it.
    pub(in crate::agent) free_hand: bool,
    /// The run ends once the session is open: no server and no prompt go out. It shows whether the
    /// agent is signed in and which models it has.
    pub(in crate::agent) only_opens: bool,
}

/// What an ACP run keeps.
#[derive(Default)]
pub(super) struct State {
    /// Messages for the agent's stdin, oldest first; the caller sends them and empties the list.
    pub(super) outgoing: Vec<Value>,
    /// The `session/cancel` notification for the caller's Stop, set once the session exists.
    pub(super) cancel: Option<Value>,
    /// The run is over: the prompt has its response, or a request failed in a way that ends it.
    pub(super) done: bool,
    /// The agent that runs, named in the errors of [`State::refusal`] and [`State::finish`].
    agent: Option<AgentKind>,
    /// The last request id; ids count up from 1.
    last_id: u64,
    /// The request whose response the run waits for.
    waiting: Option<(u64, Call)>,
    /// What `session/new` carries, kept to ask again after `authenticate`.
    session_params: Value,
    /// The workspace, the only place where the agent may read.
    root: PathBuf,
    setup: Setup,
    /// The model [`State::configure`] asked for last, to tell a refused switch from a new one.
    asked_model: Option<String>,
    prompt: String,
    session: Option<String>,
    /// OpenCode before 2.0 counts only its last model request in the prompt's response.
    partial_usage: bool,
    /// A sign-in method that only reuses saved credentials, tried once when `session/new` asks
    /// for a sign-in.
    sign_in: Option<String>,
    tools: HashMap<String, Tool>,
    /// What VeeCut refused, for the run's error.
    refused: Vec<String>,
    /// Why the prompt's turn ended, once it has its response.
    stop_reason: Option<String>,
    /// The end of stderr, at most [`STDERR_TAIL`] characters.
    stderr: String,
}

/// A request VeeCut sends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    Initialize,
    Authenticate,
    NewSession,
    Configure,
    Prompt,
}

/// What the agent reported about one tool call so far.
#[derive(Default)]
struct Tool {
    /// The tool's programmatic name, when the agent gives one.
    name: Option<String>,
    kind: Option<String>,
    status: Option<String>,
    /// The VeeCut tool this call runs under the name its agent gave it (see [`listed_tool`]). It
    /// says how the step reads and never allows anything.
    listed: Option<String>,
    input: Value,
    /// Its step ended, or VeeCut refused it; later updates change nothing.
    ended: bool,
}

impl State {
    /// Queues `initialize` and keeps what follows it: `session/new` in `root` with `veecut` (an
    /// absolute path) as the one MCP server, then `setup`, then `prompt` as the turn's only text.
    /// The server gets the workspace by name, because an agent may start it in another folder.
    pub(super) fn start(
        &mut self,
        agent: Option<AgentKind>,
        root: &Path,
        veecut: &Path,
        setup: Setup,
        prompt: &str,
    ) {
        let mut env = vec![json!({"name": AGENT_RUN_ENV, "value": "1"})];
        if let Some(project) = &setup.project {
            env.push(json!({"name": AGENT_PROJECT_ENV, "value": project.to_string_lossy()}));
        }
        // The workspace's own `.grok/config.toml` has a `veecut` server too. Grok takes that one of
        // the two, and starts none of a folder nobody told it to trust.
        let name = match agent {
            Some(AgentKind::Grok) => GROK_SERVER,
            _ => "veecut",
        };
        let server = json!({
            "name": name,
            "command": veecut.to_string_lossy(),
            "args": ["mcp", "--workspace", root.to_string_lossy()],
            "env": env
        });
        let servers = if setup.only_opens {
            vec![]
        } else {
            vec![server]
        };
        self.session_params = json!({"cwd": root.to_string_lossy(), "mcpServers": servers});
        self.root = root.to_owned();
        self.setup = setup;
        self.prompt = prompt.to_owned();
        // No file system or terminal capability, so the agent uses its own tools.
        let params = json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {"name": "veecut", "version": env!("CARGO_PKG_VERSION")}
        });
        self.request(Call::Initialize, "initialize", params);
    }

    /// Sends what `line` means: an answer fragment, else the line as a log; then the steps,
    /// plan, usage and rendering it reports. Queues VeeCut's next request and its answers to the
    /// agent's requests. A line that is no JSON-RPC 2.0 message is only a log.
    pub(super) fn decode(
        &mut self,
        common: &mut Common,
        stream: Stream,
        line: String,
        emit: &mut dyn FnMut(Output),
    ) {
        self.agent = Some(common.agent.unwrap_or(AgentKind::OhMyPi));
        if stream == Stream::Stderr {
            let text = line.trim();
            if !text.is_empty() {
                if !self.stderr.is_empty() {
                    self.stderr.push('\n');
                }
                self.stderr.push_str(tail(text, STDERR_TAIL));
                let cut = self.stderr.len() - tail(&self.stderr, STDERR_TAIL).len();
                self.stderr.replace_range(..cut, "");
            }
            // OpenCode before 2.0 retries a used-up free allowance for hours and says so only in
            // its error log.
            if self.agent == Some(AgentKind::OpenCode) && !self.done && free_limit(text) {
                self.end(common, free_limit_reached(AgentKind::OpenCode).into());
            }
            return emit(Output::Log(line));
        }
        let Some(mut message) = stdout_json(stream, &line) else {
            return emit(Output::Log(line));
        };
        if message["jsonrpc"] != "2.0" {
            return emit(Output::Log(line));
        }
        let was_rendering = common.rendering();
        match self.answer(&mut message) {
            Some(text) => emit(Output::Answer(text)),
            None => emit(Output::Log(line)),
        }
        self.handle(common, &message, emit);
        common.send_rendering(was_rendering, emit);
    }

    /// The run's error when VeeCut refused the agent a permission, even if the turn ended well.
    /// It outranks any error the agent reports after it, which the refusal may well have caused.
    pub(super) fn refusal(&self) -> anyhow::Result<()> {
        if self.refused.is_empty() {
            return Ok(());
        }
        anyhow::bail!(capped(format!(
            "VeeCut refused {} permission for {}. In VeeCut runs an agent may use VeeCut's own tools, run `veecut` commands on their own and read the workspace's files.",
            self.label(),
            self.refused.join(", ")
        )))
    }

    /// How the run ended, once the agent exited or was ended: [`State::refusal`] first; then an
    /// exit before the prompt's response, quoting the end of the agent's stderr; then a turn that
    /// ended for any reason but `end_turn`. A failure the agent reported in a JSON-RPC error is
    /// in [`Common`], for the caller to weigh after the refusal and before this.
    pub(super) fn finish(&self) -> anyhow::Result<()> {
        self.refusal()?;
        let label = self.label();
        let Some(reason) = self.stop_reason.as_deref() else {
            let mut message = format!("{label} stopped before it finished the request.");
            if !self.stderr.is_empty() {
                message.push_str(" It said: ");
                // The end of stderr holds the error, so that is the part that fits.
                let room = STDERR_TAIL.saturating_sub(message.chars().count());
                message.push_str(tail(&self.stderr, room));
            }
            anyhow::bail!(capped(message));
        };
        let why = match reason {
            "end_turn" => return Ok(()),
            "max_tokens" => "its reply reached the model's token limit",
            "max_turn_requests" => "it reached its limit of model requests for one request",
            "refusal" => "it refused to go on",
            "cancelled" => "it cancelled the request",
            other => anyhow::bail!(capped(format!(
                "{label} stopped before it finished, giving the reason \"{other}\"."
            ))),
        };
        anyhow::bail!("{label} stopped before it finished: {why}.")
    }

    fn label(&self) -> &'static str {
        self.agent.map_or("The agent", AgentKind::label)
    }

    /// Whether `params` names this run's session.
    fn ours(&self, params: &Value) -> bool {
        self.session
            .as_deref()
            .is_some_and(|session| params["sessionId"] == session)
    }

    /// The text of one of this session's answer chunks, taken out of `message`.
    fn answer(&self, message: &mut Value) -> Option<String> {
        let params = &message["params"];
        if message["method"] != "session/update"
            || !self.ours(params)
            || params["update"]["sessionUpdate"] != "agent_message_chunk"
            || params["update"]["content"]["type"] != "text"
        {
            return None;
        }
        match message
            .pointer_mut("/params/update/content/text")
            .map(Value::take)
        {
            Some(Value::String(text)) if !text.is_empty() => Some(text),
            _ => None,
        }
    }

    fn handle(&mut self, common: &mut Common, message: &Value, emit: &mut dyn FnMut(Output)) {
        let params = &message["params"];
        match (message["method"].as_str(), message.get("id")) {
            (Some("session/update"), None) if self.ours(params) => {
                self.update(common, &params["update"], emit);
            }
            // Once the run is over the agent's input is closed, so its requests go unanswered.
            (Some(_), Some(_)) if self.done => {}
            (Some("session/request_permission"), Some(id)) => {
                self.permission(common, id.clone(), params, emit);
            }
            // VeeCut offers the agent no file system, terminal or other methods; the agent hears
            // so and goes on.
            (Some(_), Some(id)) => self.respond_error(id.clone(), -32601, "Method not found"),
            (None, Some(id)) => self.response(common, id, message, emit),
            _ => {}
        }
    }

    fn update(&mut self, common: &mut Common, update: &Value, emit: &mut dyn FnMut(Output)) {
        match update["sessionUpdate"].as_str() {
            Some("tool_call" | "tool_call_update") => self.tool(common, update, emit),
            Some("plan") => emit_plan(&update["entries"], emit),
            Some("config_option_update") => answers(common, &update["configOptions"]),
            // Qwen Code counts each model request by itself, on a chunk without text.
            Some("agent_message_chunk") => add_usage(common, &update["_meta"]["usage"], emit),
            Some("usage_update") => {
                // `used` and `size` are the context window now, not tokens spent, so the token
                // totals stay unknown. Cost counts in US dollars only: another unit, or an amount
                // that is negative or not finite, makes it unknown; no cost keeps the last one.
                let usage = &mut common.usage;
                usage.context_tokens = update["used"].as_u64().or(usage.context_tokens);
                usage.context_capacity = update["size"].as_u64().or(usage.context_capacity);
                let cost = &update["cost"];
                if !cost.is_null() {
                    let amount = cost["amount"].as_f64();
                    let usd = cost["currency"] == "USD";
                    usage.cost_usd = amount.filter(|a| usd && a.is_finite() && *a >= 0.0);
                }
                emit(Output::Usage(usage.clone()));
            }
            // Message and thought chunks, commands, modes and titles are an answer or a log.
            _ => {}
        }
    }

    /// A tool call and its updates as one step with the call's id. An update that says more
    /// about a running call sends its step again, under its first start.
    fn tool(&mut self, common: &mut Common, update: &Value, emit: &mut dyn FnMut(Output)) {
        let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        let tool = self.tools.entry(id.to_owned()).or_default();
        let mut changed = tool.merge(update);
        if tool.listed.is_none()
            && let Some(agent) = self.agent
            && let Some(name) = update["name"].as_str().or(update["title"].as_str())
            && let Some(veecut) = listed_tool(agent, name)
        {
            tool.listed = Some(veecut.to_owned());
            changed = true;
        }
        if tool.ended {
            return;
        }
        match update["status"].as_str() {
            Some(status @ ("completed" | "failed")) => {
                tool.ended = true;
                let ok = status == "completed";
                let output = tool_result(update);
                let result = if ok || !output.trim().is_empty() {
                    output.as_str()
                } else {
                    "The agent reported that this step failed."
                };
                end_step(common, id, tool, ok, result, emit);
            }
            _ if changed || !common.pending_steps.contains_key(id) => {
                show_running(common, id, tool, emit);
            }
            _ => {}
        }
    }

    /// Answers a permission request: allow once what VeeCut allows, refuse once anything else,
    /// never an "always" option. A refusal ends the call's step as failed and fails the run.
    fn permission(
        &mut self,
        common: &mut Common,
        id: Value,
        params: &Value,
        emit: &mut dyn FnMut(Output),
    ) {
        if !self.ours(params) {
            return self.respond_error(id, -32002, "Unknown session");
        }
        let call = &params["toolCall"];
        let Some(tool_id) = call["toolCallId"].as_str().filter(|text| !text.is_empty()) else {
            return self.respond_error(id, -32602, "Invalid params");
        };
        let tool = self.tools.entry(tool_id.to_owned()).or_default();
        tool.merge(call);
        // An option without a string id counts as not offered.
        let offered = |kind: &str| {
            params["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|option| option["kind"] == kind && option["optionId"].is_string())
                .map(|option| option["optionId"].clone())
        };
        let allow = if self.setup.free_hand || tool.allowed(&self.root) {
            offered("allow_once")
        } else {
            None
        };
        let outcome = match allow {
            Some(option) => json!({"outcome": "selected", "optionId": option}),
            None => {
                let subject = tool.subject(call["title"].as_str());
                if !tool.ended {
                    tool.ended = true;
                    end_step(common, tool_id, tool, false, REFUSED, emit);
                }
                if !self.refused.contains(&subject) {
                    self.refused.push(subject);
                }
                match offered("reject_once") {
                    Some(option) => json!({"outcome": "selected", "optionId": option}),
                    None => json!({"outcome": "cancelled"}),
                }
            }
        };
        self.respond(id, json!({"outcome": outcome}));
    }

    /// The response to the request the run waits for; any other response is only logged.
    fn response(
        &mut self,
        common: &mut Common,
        id: &Value,
        message: &Value,
        emit: &mut dyn FnMut(Output),
    ) {
        let Some((waiting, call)) = self.waiting else {
            return;
        };
        if id.as_u64() != Some(waiting) {
            return;
        }
        self.waiting = None;
        let error = &message["error"];
        if !error.is_null() {
            return self.failed(common, call, error);
        }
        let result = &message["result"];
        match call {
            Call::Initialize if result["protocolVersion"] != 1 => {
                let error = anyhow!(
                    "{} answered with ACP version {}; VeeCut speaks version 1.",
                    self.label(),
                    result["protocolVersion"]
                );
                self.end(common, error);
            }
            Call::Initialize => {
                let info = &result["agentInfo"];
                let agent = info["name"].as_str().unwrap_or_default();
                self.partial_usage = agent == "OpenCode"
                    && info["version"]
                        .as_str()
                        .is_some_and(|v| v.starts_with("1."));
                // A `terminal` method is an interactive login and never goes to `authenticate`.
                self.sign_in = result["authMethods"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|method| matches!(method["type"].as_str(), None | Some("agent")))
                    .filter_map(|method| method["id"].as_str())
                    .find(|id| saved_credentials(agent, id))
                    .map(str::to_owned);
                self.new_session();
            }
            Call::Authenticate => self.new_session(),
            Call::NewSession => match result["sessionId"].as_str() {
                Some(_) if self.setup.only_opens => {
                    self.stop_reason = Some("end_turn".into());
                    self.done = true;
                }
                Some(session) => {
                    self.open_session(session);
                    self.configure(common, &result["configOptions"]);
                }
                None => {
                    let error = anyhow!("{} did not start a session.", self.label());
                    self.end(common, error);
                }
            },
            Call::Configure => self.configure(common, &result["configOptions"]),
            Call::Prompt => {
                if !self.partial_usage {
                    add_usage(common, &result["usage"], emit);
                    // Grok's place for it.
                    add_usage(common, &result["_meta"]["usage"], emit);
                }
                let reason = result["stopReason"].as_str().unwrap_or("unknown");
                self.stop_reason = Some(reason.to_owned());
                self.done = true;
            }
        }
    }

    /// Ends the run on an error response to `call`, except that a `session/new` refused for
    /// want of a sign-in tries a saved-credentials method once.
    fn failed(&mut self, common: &mut Common, call: Call, error: &Value) {
        let kind = error_kind(error);
        if call == Call::NewSession
            && kind == Some(FailureKind::SignedOut)
            && let Some(method) = self.sign_in.take()
        {
            let params = json!({"methodId": method});
            return self.request(Call::Authenticate, "authenticate", params);
        }
        let said = said(error);
        common.failure = Some(common.reported(AgentKind::OhMyPi, kind, &said, true));
        self.done = true;
    }

    /// Ends the run with VeeCut's own `error`.
    fn end(&mut self, common: &mut Common, error: anyhow::Error) {
        common.failure = Some(Reported {
            error,
            terminal: true,
        });
        self.done = true;
    }

    fn new_session(&mut self) {
        let params = self.session_params.clone();
        self.request(Call::NewSession, "session/new", params);
    }

    /// Opens `session`: Stop can cancel it from now on.
    fn open_session(&mut self, session: &str) {
        self.cancel = Some(json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": {"sessionId": session}
        }));
        self.session = Some(session.to_owned());
    }

    /// Asks for the next part of [`Setup`] the session does not have yet, given its current
    /// config `options`; once they match, the prompt goes out. A model is set before the effort,
    /// because each model has efforts of its own. Nothing is sent to a model nobody chose.
    fn configure(&mut self, common: &mut Common, options: &Value) {
        let agent = self.agent.unwrap_or(AgentKind::OpenCode);
        answers(common, options);
        let model = config_option(options, "model");
        let offered = |id: &str| model.is_some_and(|option| offers(&option["options"], id));
        let setup = &self.setup;
        let chosen = setup.model.as_deref();
        let wanted = match chosen.filter(|id| !setup.gives_way || offered(id)) {
            Some(chosen) => Some(chosen.to_owned()),
            None => {
                let free = setup.free.iter().find(|id| offered(id));
                free.map(|id| (*id).to_owned())
            }
        };
        if let Some(wanted) = wanted {
            let current = model.and_then(|option| option["currentValue"].as_str());
            if current != Some(wanted.as_str()) {
                if !offered(&wanted) || self.asked_model.as_ref() == Some(&wanted) {
                    return self.end(common, model_missing(agent, &wanted).into());
                }
                self.asked_model = Some(wanted.clone());
                return self.set_option(model, &wanted);
            }
            common.model = Some(wanted);
        } else if !self.setup.free.is_empty() {
            return self.end(common, no_free_model(agent).into());
        }
        if let Some(effort) = self.setup.effort.take()
            && let Some(option) = config_option(options, "thought_level")
            && option["currentValue"] != *effort
            && offers(&option["options"], &effort)
        {
            return self.set_option(Some(option), &effort);
        }
        let prompt = std::mem::take(&mut self.prompt);
        let params = json!({
            "sessionId": self.session,
            "prompt": [{"type": "text", "text": prompt}]
        });
        self.request(Call::Prompt, "session/prompt", params);
    }

    fn set_option(&mut self, option: Option<&Value>, value: &str) {
        let params = json!({
            "sessionId": self.session,
            "configId": option.map(|option| &option["id"]),
            "value": value
        });
        self.request(Call::Configure, "session/set_config_option", params);
    }

    fn request(&mut self, call: Call, method: &str, params: Value) {
        self.last_id += 1;
        let id = self.last_id;
        self.waiting = Some((id, call));
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.outgoing.push(message);
    }

    fn respond(&mut self, id: Value, result: Value) {
        let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
        self.outgoing.push(reply);
    }

    fn respond_error(&mut self, id: Value, code: i64, message: &str) {
        let error = json!({"code": code, "message": message});
        let reply = json!({"jsonrpc": "2.0", "id": id, "error": error});
        self.outgoing.push(reply);
    }
}

impl Tool {
    /// Takes the fields `update` sets, and says whether any changed. A missing or null field
    /// keeps its value, as in ACP's updates. omp's tool calls carry no name at all, and its
    /// permission requests (only for `bash`, `edit`, `delete` and `move`) give it as `toolName`;
    /// Qwen Code has that in `_meta`. Grok wraps the name and input of an MCP tool in its own.
    fn merge(&mut self, update: &Value) -> bool {
        let mut changed = false;
        let mut input = &update["rawInput"];
        let mut name = update["name"]
            .as_str()
            .or(update["toolName"].as_str())
            .or(update["_meta"]["toolName"].as_str());
        if input["variant"] == "MCPTool" {
            name = input["tool_name"].as_str();
            input = &input["tool_input"];
        }
        for (field, value) in [
            (&mut self.name, name),
            (&mut self.kind, update["kind"].as_str()),
            (&mut self.status, update["status"].as_str()),
        ] {
            if let Some(value) = value
                && field.as_deref() != Some(value)
            {
                *field = Some(value.to_owned());
                changed = true;
            }
        }
        if !input.is_null() && *input != self.input {
            self.input = input.clone();
            changed = true;
        }
        changed
    }

    /// The VeeCut MCP tool this call runs: by its name, `mcp__veecut_<tool>` or
    /// `mcp__veecut__<tool>`, or as a write to omp's device `xd://mcp__veecut_<tool>`. omp
    /// sends a device write without a name, as kind `execute` with the device as its path.
    fn veecut_tool(&self) -> Option<&str> {
        let device = || veecut_mcp(self.input["path"].as_str()?.strip_prefix("xd://")?);
        match (self.name.as_deref(), self.kind.as_deref()) {
            (Some("write"), _) | (None, Some("execute")) => device(),
            (Some(name), _) => veecut_mcp(name),
            (None, _) => None,
        }
    }

    /// Whether VeeCut lets the call go ahead, as Claude's allowed tools do: VeeCut's MCP tools,
    /// a shell command that runs `veecut` alone, and reading a file of the workspace in `root` that
    /// holds no keys. Only structured fields count, never the title the agent wrote.
    ///
    /// ponytail: these fields are the agent's own report, not a sandbox; an agent can mislabel a
    /// call or run it without asking. The agent's approval policy and VeeCut's MCP server stay
    /// the real boundary.
    fn allowed(&self, root: &Path) -> bool {
        if self.veecut_tool().is_some() {
            return true;
        }
        match (self.kind.as_deref(), self.name.as_deref()) {
            (Some("execute"), _) => self.input["command"].as_str().is_some_and(veecut_command),
            (Some("read"), _) | (_, Some("read" | "Read")) => {
                self.input["command"].is_null() && self.reads_in(root)
            }
            _ => false,
        }
    }

    /// Whether every file the call names is in `root` and holds no keys, links followed.
    fn reads_in(&self, root: &Path) -> bool {
        let Ok(inside) = root.canonicalize() else {
            return false;
        };
        let ours = |path: &str| {
            let path = root.join(path);
            path.canonicalize().is_ok_and(|file| {
                file.starts_with(&inside) && !names_keys(&file) && !names_keys(&path)
            })
        };
        let named = ["path", "file_path", "filePath"];
        let mut named = named
            .iter()
            .filter_map(|key| self.input[*key].as_str())
            .peekable();
        named.peek().is_some() && named.all(ours)
    }

    /// The step this call shows as. VeeCut's tools and `veecut` commands read as they do from
    /// other agents; anything else goes by its ACP kind, else its name.
    fn describe(&self) -> StepDescription {
        if let Some(tool) = self.veecut_tool().or(self.listed.as_deref()) {
            return describe_tool(&format!("mcp__veecut__{tool}"), &self.input);
        }
        let tool = match self.kind.as_deref() {
            Some("read") => "read",
            Some("edit" | "delete" | "move") => "edit",
            Some("search") => "grep",
            Some("execute") => "bash",
            Some("fetch") => "websearch",
            Some("think") => "todowrite",
            _ => self.name.as_deref().unwrap_or("tool"),
        };
        describe_tool(tool, &self.input)
    }

    /// What the call asked for, as a person reads it: its command, else its name, else the
    /// title the agent wrote.
    fn subject(&self, title: Option<&str>) -> String {
        let subject = self.input["command"]
            .as_str()
            .or(self.name.as_deref())
            .or(title);
        match subject {
            Some(text) => {
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                format!("`{text}`")
            }
            None => "an unnamed tool".into(),
        }
    }
}

/// Shows tool `id` as running with what is known of it now: begins its step, or sends the
/// begun one again under its first start. It counts as rendering while it is a VeeCut render.
fn show_running(common: &mut Common, id: &str, tool: &Tool, emit: &mut dyn FnMut(Output)) {
    let step = tool.describe();
    if step.kind == StepKind::Render {
        common.render_tools.insert(id.to_owned());
    } else {
        common.render_tools.remove(id);
    }
    match common.pending_steps.get(id) {
        Some(&(start, _)) => emit(step.output(id.to_owned(), Some(start), None, None, "")),
        None => common.begin_step(id, step, Instant::now(), emit),
    }
}

/// Ends tool `id`'s step as `ok` with `result`, described as the call stands now, under its
/// first start when it began.
fn end_step(
    common: &mut Common,
    id: &str,
    tool: &Tool,
    ok: bool,
    result: &str,
    emit: &mut dyn FnMut(Output),
) {
    common.render_tools.remove(id);
    let start = common.pending_steps.remove(id).map(|(start, _)| start);
    let end = Some(Instant::now());
    emit(
        tool.describe()
            .output(id.to_owned(), start, end, Some(ok), result),
    );
}

/// What a finished tool returned: its `rawOutput` as text or MCP-style content, else the text
/// of its ACP content.
fn tool_result(update: &Value) -> String {
    let raw = &update["rawOutput"];
    let text = match result_text(raw) {
        "" => result_text(&raw["content"]),
        text => text,
    };
    if !text.is_empty() {
        return text.to_owned();
    }
    update["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["content"]["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The last `chars` characters of `text`.
fn tail(text: &str, chars: usize) -> &str {
    let skip = text.chars().count().saturating_sub(chars);
    text.char_indices()
        .nth(skip)
        .map_or("", |(start, _)| &text[start..])
}

/// The VeeCut MCP tool `name` stands for: `mcp__veecut__<tool>`, omp's `mcp__veecut_<tool>`, or
/// Grok's `veecut-app__<tool>`.
///
/// ponytail: a server the user named `veecut_<x>` in their own omp config also mints
/// `mcp__veecut_<x>_<tool>`. omp's ACP sessions load only the servers `session/new` passes,
/// unless its `mcp.acpServers` setting names more; check VeeCut's tool list if that matters.
fn veecut_mcp(name: &str) -> Option<&str> {
    let tool = name
        .strip_prefix("mcp__veecut__")
        .or_else(|| name.strip_prefix("mcp__veecut_"))
        .or_else(|| name.strip_prefix(GROK_SERVER)?.strip_prefix("__"))?;
    is_tool_name(tool).then_some(tool)
}

/// The VeeCut MCP tool in the name `agent` lists it under: OpenCode's `veecut_<tool>`, before 2.0
/// only in the call's title, or Hermes' `mcp__editor_veecut_<id>__<tool>`, always in the title.
fn listed_tool(agent: AgentKind, name: &str) -> Option<&str> {
    let tool = match agent {
        AgentKind::OpenCode | AgentKind::Key(_) => name.strip_prefix("veecut_")?,
        AgentKind::Hermes => {
            let (id, tool) = name.strip_prefix("mcp__editor_veecut_")?.split_once("__")?;
            id.bytes().all(|b| b.is_ascii_hexdigit()).then_some(tool)?
        }
        _ => return None,
    };
    is_tool_name(tool).then_some(tool)
}

/// Only lower-case letters, digits and `_`, so nothing can trail a tool's name.
fn is_tool_name(tool: &str) -> bool {
    let valid = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    !tool.is_empty() && tool.bytes().all(valid)
}

/// Whether shell `command` runs the `veecut` program alone, like Claude's `Bash(veecut *)`: its
/// first word is exactly `veecut`, and nothing outside quotes runs another command, redirects or
/// substitutes (`;`, `&`, `|`, `<`, `>`, `(`, `)`, `$`, backquotes, line breaks). Inside double
/// quotes `$` and backquotes are refused too. Quoted text, JSON included, stays one argument.
///
/// ponytail: a quote-aware scan for one command, not a shell parser. Harmless forms such as
/// `2>&1` or `"$HOME"` are refused rather than modelled.
fn veecut_command(command: &str) -> bool {
    let Some(args) = command.trim().strip_prefix("veecut") else {
        return false;
    };
    if !(args.is_empty() || args.starts_with([' ', '\t'])) {
        return false;
    }
    let mut quote = None;
    let mut chars = args.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => {
                chars.next();
            }
            (Some(_), '$' | '`') => return false,
            (None, '\'' | '"') => quote = Some(c),
            (None, ';' | '&' | '|' | '<' | '>' | '(' | ')' | '$' | '`' | '\n' | '\r') => {
                return false;
            }
            _ => {}
        }
    }
    quote.is_none()
}

/// The session option of `category` in ACP's `configOptions`.
fn config_option<'a>(options: &'a Value, category: &str) -> Option<&'a Value> {
    options
        .as_array()?
        .iter()
        .find(|option| option["category"] == category)
}

/// Keeps the model a session says it uses, which the agent can change on its own.
fn answers(common: &mut Common, options: &Value) {
    let model = config_option(options, "model").and_then(|option| option["currentValue"].as_str());
    if let Some(model) = model {
        common.usage.model = Some(model.to_owned());
    }
}

/// Whether a select's `options`, flat or in named groups, hold `value`.
fn offers(options: &Value, value: &str) -> bool {
    options
        .as_array()
        .into_iter()
        .flatten()
        .any(|option| option["value"] == value || offers(&option["options"], value))
}

/// Adds the tokens in `counted`, for a whole turn or one model request. ACP's total includes the
/// cache, which some agents leave out of the input count and others do not.
fn add_usage(common: &mut Common, counted: &Value, emit: &mut dyn FnMut(Output)) {
    let Some(total) = counted["totalTokens"].as_u64().filter(|total| *total > 0) else {
        return;
    };
    let output = count(&counted["outputTokens"]) + count(&counted["thoughtTokens"]);
    let cached = count(&counted["cachedReadTokens"]) + count(&counted["cachedWriteTokens"]);
    let usage = &mut common.usage;
    usage.output_tokens += output;
    usage.cached_tokens += cached;
    usage.input_tokens += total.saturating_sub(output + cached);
    emit(Output::Usage(usage.clone()));
}

/// The models in `line`, when it is the answer that opens a session: an id and a name each.
pub(in crate::agent) fn offered_models(line: &str) -> Vec<(String, String)> {
    fn list(options: &Value, models: &mut Vec<(String, String)>) {
        for option in options.as_array().into_iter().flatten() {
            if let Some(id) = option["value"].as_str() {
                let name = option["name"].as_str().unwrap_or(id);
                models.push((id.to_owned(), name.to_owned()));
            }
            list(&option["options"], models);
        }
    }
    let mut models = Vec::new();
    if let Ok(message) = serde_json::from_str::<Value>(line)
        && let Some(option) = config_option(&message["result"]["configOptions"], "model")
    {
        list(&option["options"], &mut models);
    }
    models
}

/// Whether a line of OpenCode's error log says its free allowance is used up.
fn free_limit(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    [
        "free usage limit reached",
        "freeusagelimiterror",
        "free usage exceeded",
    ]
    .iter()
    .any(|words| line.contains(words))
}

fn free_limit_reached(agent: AgentKind) -> Unavailable {
    Unavailable::new(
        agent,
        FailureKind::Limit,
        format!(
            "{}'s free allowance is used up. It can take a day or more to come back; pick another agent or model.",
            agent.label()
        ),
    )
}

fn model_missing(agent: AgentKind, model: &str) -> Unavailable {
    Unavailable::new(
        agent,
        FailureKind::ModelUnavailable,
        format!(
            "{} does not offer the model {model} any more. Pick another model or agent.",
            agent.label()
        ),
    )
}

fn no_free_model(agent: AgentKind) -> Unavailable {
    Unavailable::new(
        agent,
        FailureKind::ModelUnavailable,
        format!(
            "{} offers no free model that keeps your text private right now, so VeeCut sent nothing. Pick a model for it, or another agent.",
            agent.label()
        ),
    )
}

/// Whether sign-in method `id` of the agent named `agent` in its `agentInfo` only reuses
/// credentials saved on this computer, so asking for it never opens a login: omp's `agent`
/// ("Use existing local credentials") and Grok's `cached_token`.
fn saved_credentials(agent: &str, id: &str) -> bool {
    matches!((agent, id), ("omp", "agent") | (_, "cached_token"))
}

/// The kind a JSON-RPC `error` names by its code and data alone; its words are never read.
/// -32000 is ACP's "authentication required". Then an exact tag in `data.code`, `data.type` or
/// `data.kind`; then the provider HTTP status, which omp puts in `data.httpStatus`, OpenCode in
/// `data.status` and Grok in `data.http_status`; 402 is a key with no money left on it, and any
/// other error status a refusal. -32003 is a limit only with the quota fields of ACP's limits
/// proposal, because omp also sends it for a busy session.
fn error_kind(error: &Value) -> Option<FailureKind> {
    let data = &error["data"];
    let code = error["code"].as_i64();
    if code == Some(-32000) {
        return Some(FailureKind::SignedOut);
    }
    if let Some(kind) = tagged_kind(data) {
        return Some(kind);
    }
    let quota = ["poolId", "meterId", "resetsAt"]
        .iter()
        .any(|key| !data[*key].is_null());
    let status = ["httpStatus", "status", "http_status"]
        .iter()
        .find_map(|key| data[*key].as_u64());
    match (code, status) {
        (_, Some(401 | 403)) => Some(FailureKind::SignedOut),
        (_, Some(402 | 429)) => Some(FailureKind::Limit),
        (Some(-32003), _) if quota => Some(FailureKind::Limit),
        (_, Some(400..)) => Some(FailureKind::Refused),
        // All OpenCode 1 says of a refused key, an empty account or an outage.
        _ if data["errorName"] == "APIError" => Some(FailureKind::Refused),
        _ => None,
    }
}

/// The kind an exact tag in an error's `data.code`, `data.type`, `data.kind` or `data.errorName`
/// names: an unavailable model, a usage or rate limit, or a refused sign-in.
fn tagged_kind(data: &Value) -> Option<FailureKind> {
    ["code", "type", "kind", "errorName"]
        .iter()
        .find_map(|key| match data[*key].as_str()? {
            "model_not_found" | "model_unavailable" | "unsupported_model" => {
                Some(FailureKind::ModelUnavailable)
            }
            "rate_limit_exceeded" | "usage_limit" | "rate_limited" | "quota_exceeded" => {
                Some(FailureKind::Limit)
            }
            // OpenCode 2's names.
            "provider.free-limit" | "provider.go-limit" | "provider.quota" => {
                Some(FailureKind::Limit)
            }
            "provider.auth" | "ProviderAuthError" => Some(FailureKind::SignedOut),
            _ => None,
        })
}

/// The words of JSON-RPC `error`: its message, then the detail its data gives as text.
fn said(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("an error").trim();
    let data = &error["data"];
    match data["details"].as_str().or(data.as_str()).map(str::trim) {
        Some(detail) if !detail.is_empty() && detail != message => format!("{message}: {detail}"),
        _ => message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::protocol::tests::{last_usage, unavailable_in};
    use crate::agent::{PlanItem, PlanState, Usage};

    // Real `initialize` and `session/new` answers, stdout only, recorded on 2026-12-11 with an
    // empty HOME: omp 18.8.3 (`omp acp`, then with `--model apple/on-device --thinking off`)
    // and OpenCode 1.18.23 open a session; Grok 1.0.77, Gemini CLI 0.46.0 and Antigravity
    // 1.5.28 refuse `session/new` without a sign-in.
    const OMP: &str = include_str!("testdata/acp-omp.jsonl");
    const OMP_MODEL: &str = include_str!("testdata/acp-omp-model.jsonl");
    const OPENCODE: &str = include_str!("testdata/acp-opencode.jsonl");
    const GROK: &str = include_str!("testdata/acp-grok.jsonl");
    const GEMINI: &str = include_str!("testdata/acp-gemini.jsonl");
    const AGY: &str = include_str!("testdata/acp-agy.jsonl");

    const PROMPT: &str = "Make the captions \"bigger\"\n  and keep every word.";
    const INITIALIZED: &str =
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#;
    const END_TURN: &str = r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#;

    /// One run: the client's state, and what the caller got from it.
    struct Run {
        state: State,
        common: Common,
        out: Vec<Output>,
    }

    impl Run {
        fn new() -> Self {
            Run::with(None, Setup::default())
        }

        fn with(agent: Option<AgentKind>, setup: Setup) -> Self {
            let mut state = State::default();
            let (root, veecut) = (Path::new("/work/space"), Path::new("/bin/veecut"));
            state.start(agent, root, veecut, setup, PROMPT);
            Run {
                state,
                common: Common {
                    agent,
                    ..Common::default()
                },
                out: Vec::new(),
            }
        }

        /// The method and the model or effort of every request queued since the last call.
        fn asked(&mut self) -> Vec<(String, String)> {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            self.sent()
                .iter()
                .map(|message| (text(&message["method"]), text(&message["params"]["value"])))
                .collect()
        }

        /// A run whose session `s1` is open and whose prompt (id 3) went out.
        fn open() -> Self {
            let mut run = Run::new();
            run.line(INITIALIZED);
            run.line(r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#);
            run.sent();
            run.out.clear();
            run
        }

        fn line(&mut self, line: &str) {
            self.feed(Stream::Stdout, line);
        }

        fn send(&mut self, message: Value) {
            self.line(&message.to_string());
        }

        fn feed(&mut self, stream: Stream, line: &str) {
            let out = &mut self.out;
            self.state
                .decode(&mut self.common, stream, line.into(), &mut |o| out.push(o));
        }

        /// What the client queued since the last call.
        fn sent(&mut self) -> Vec<Value> {
            std::mem::take(&mut self.state.outgoing)
        }

        /// The kind of the reported failure: `None` for an ordinary error.
        fn failure_kind(&self) -> Option<FailureKind> {
            let reported = self.common.failure.as_ref().expect("a reported failure");
            unavailable_in(reported).map(|failure| failure.kind)
        }
    }

    /// A `session/update` of session `s1`.
    fn update(update: Value) -> Value {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": update}})
    }

    /// A permission request of session `s1`.
    fn ask(id: u64, tool_call: Value, options: &Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {"sessionId": "s1", "toolCall": tool_call, "options": options}})
    }

    /// Every kind of option, the "always" ones first, so only the kind picks the right one.
    fn options() -> Value {
        json!([
            {"optionId": "yes-always", "name": "Always allow", "kind": "allow_always"},
            {"optionId": "yes", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "no-always", "name": "Always reject", "kind": "reject_always"},
            {"optionId": "no", "name": "Reject", "kind": "reject_once"}
        ])
    }

    /// The steps sent: id, kind, label, and how each ended (`None` while it runs).
    fn steps(out: &[Output]) -> Vec<(&str, StepKind, &str, Option<bool>)> {
        out.iter()
            .filter_map(|output| match output {
                Output::Step {
                    id,
                    kind,
                    label,
                    ok,
                    ..
                } => Some((id.as_str(), *kind, label.as_str(), *ok)),
                _ => None,
            })
            .collect()
    }

    fn details<'a>(out: &'a [Output], step: &str) -> Vec<&'a str> {
        out.iter()
            .filter_map(|output| match output {
                Output::Step { id, detail, .. } if id == step => Some(detail.as_str()),
                _ => None,
            })
            .collect()
    }

    fn rendering(out: &[Output]) -> Vec<bool> {
        out.iter()
            .filter_map(|output| match output {
                Output::Rendering(on) => Some(*on),
                _ => None,
            })
            .collect()
    }

    fn id_of(line: &str) -> Option<u64> {
        serde_json::from_str::<Value>(line).ok()?["id"].as_u64()
    }

    /// Feeds a recording in the order the client asks: the `initialize` answer first, then every
    /// other line as recorded.
    fn replay(run: &mut Run, recording: &str) {
        let (first, rest): (Vec<&str>, Vec<&str>) =
            recording.lines().partition(|line| id_of(line) == Some(1));
        for line in first.into_iter().chain(rest) {
            run.line(line);
        }
    }

    #[test]
    fn real_handshakes_open_with_initialize_then_veecut_mcp_then_the_prompt() {
        for (recording, session) in [
            (OMP, "01a261a5-7213-7000-b233-9b2aa5638849"),
            (OMP_MODEL, "01a261ad-2098-7000-9b2b-2f18105f99d4"),
            (OPENCODE, "ses_d9e59fa1effeARjlzasXL6WpBe"),
        ] {
            let mut run = Run::new();
            let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}, "clientInfo": {"name": "veecut", "version": env!("CARGO_PKG_VERSION")}}});
            assert_eq!(run.sent(), [initialize]);
            let mut lines = recording.lines();
            run.line(lines.next().unwrap());
            let new = json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": "/work/space", "mcpServers": [{"name": "veecut", "command": "/bin/veecut", "args": ["mcp", "--workspace", "/work/space"], "env": [{"name": "VEECUT_AGENT_RUN", "value": "1"}]}]}});
            assert_eq!(run.sent(), [new]);
            // Stop has nothing to cancel before the session exists.
            assert!(run.state.cancel.is_none());
            for line in lines {
                run.line(line);
            }
            let prompt = json!({"jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {"sessionId": session, "prompt": [{"type": "text", "text": PROMPT}]}});
            assert_eq!(run.sent(), [prompt]);
            let cancel = json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}});
            assert_eq!(run.state.cancel, Some(cancel));
            // Every line is a log; OpenCode's command list after the session is one too.
            assert!(run.out.iter().all(|o| matches!(o, Output::Log(_))));
            assert!(!run.state.done && run.common.failure.is_none());
            run.line(END_TURN);
            assert!(run.state.done);
            assert!(run.sent().is_empty());
            run.state.finish().unwrap();
        }
    }

    // One scripted edit each by real OpenCode 1.19.4 and 2.6.7, stdout only, recorded on
    // 2026-12-23 with an empty HOME and a model served by a local script: `initialize`,
    // `session/new`, the switch from model `mock/a` to `mock/m`, then the prompt (id 4).
    const OPENCODE_1_RUN: &str = include_str!("testdata/acp-opencode-1-run.jsonl");
    const OPENCODE_2_RUN: &str = include_str!("testdata/acp-opencode-2-run.jsonl");

    fn wants(model: Option<&str>, free: &'static [&'static str], effort: Option<&str>) -> Setup {
        Setup {
            model: model.map(str::to_owned),
            free,
            effort: effort.map(str::to_owned),
            ..Setup::default()
        }
    }

    #[test]
    fn both_opencode_versions_switch_to_the_model_before_the_prompt_goes_out() {
        for (recording, ok, tokens) in [
            // 1.x counts only its last request, so no total is claimed for the run.
            (OPENCODE_1_RUN, Some(true), 0),
            // 2.6.7 refused the array of ops that the MCP schema of the day called a string.
            (OPENCODE_2_RUN, Some(false), 330),
        ] {
            for setup in [
                wants(Some("mock/m"), &["mock/a"], None),
                wants(None, &["mock/gone", "mock/m", "mock/a"], Some("ultra")),
            ] {
                let mut run = Run::with(Some(AgentKind::OpenCode), setup);
                let mut lines = recording.lines();
                run.line(lines.next().unwrap());
                run.sent();
                run.line(lines.next().unwrap());
                let switch = json!({"jsonrpc": "2.0", "id": 3, "method": "session/set_config_option", "params": {"sessionId": "ses_1", "configId": "model", "value": "mock/m"}});
                assert_eq!(run.sent(), [switch]);
                for line in lines.by_ref() {
                    run.line(line);
                    if id_of(line) == Some(3) {
                        break;
                    }
                }
                // An effort the model does not have is left out, not sent.
                assert_eq!(run.asked(), [("session/prompt".into(), String::new())]);
                for line in lines {
                    run.line(line);
                }
                assert!(run.state.done && run.common.failure.is_none());
                run.state.finish().unwrap();
                assert_eq!(run.common.model.as_deref(), Some("mock/m"));
                let usage = last_usage(&run.out);
                assert_eq!(usage.model.as_deref(), Some("mock/m"));
                assert_eq!(usage.total_tokens(), tokens);
                assert_eq!(usage.cost_usd, Some(0.0));
                // The tool's name says what the step does, though 1.x sends it only as a title.
                let steps = steps(&run.out);
                assert!(
                    steps
                        .iter()
                        .all(|(_, _, label, _)| !label.contains("a tool")),
                    "{steps:?}"
                );
                assert_eq!(steps.last().unwrap().3, ok);
            }
        }
    }

    #[test]
    fn nothing_is_sent_to_a_model_nobody_chose() {
        const PAID: &str = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1","configOptions":[{"id":"model","category":"model","currentValue":"vendor/paid","options":[{"value":"vendor/paid"},{"value":"opencode/trains-free"}]}]}}"#;
        let refused = |setup: Setup, session: &str| {
            let mut run = Run::with(Some(AgentKind::OpenCode), setup);
            run.line(INITIALIZED);
            run.sent();
            run.line(session);
            assert!(run.sent().is_empty() && run.state.done, "{session}");
            assert_eq!(run.failure_kind(), Some(FailureKind::ModelUnavailable));
            run.common.failure.unwrap().error.to_string()
        };
        // The free models VeeCut may pick are gone: it does not settle for what is current.
        let none = refused(wants(None, &["opencode/a-free"], None), PAID);
        assert!(none.contains("sent nothing"), "{none}");
        // A chosen model that left, and a session that names no model at all.
        let gone = refused(wants(Some("vendor/gone"), &["vendor/paid"], None), PAID);
        assert!(gone.contains("vendor/gone"), "{gone}");
        let bare = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#;
        refused(wants(None, &["opencode/a-free"], None), bare);
        refused(wants(Some("vendor/paid"), &[], None), bare);

        // One that gives way goes to a free one, and never to the current one that costs money.
        let gives_way = |free| Setup {
            gives_way: true,
            ..wants(Some("opencode/gone-free"), free, None)
        };
        refused(gives_way(&["opencode/a-free"]), PAID);
        let mut run = Run::with(
            Some(AgentKind::OpenCode),
            gives_way(&["opencode/a-free", "opencode/trains-free"]),
        );
        run.line(INITIALIZED);
        run.sent();
        run.line(PAID);
        assert_eq!(run.asked()[0].1, "opencode/trains-free");

        // An agent that says yes and keeps its model gets one try, never the prompt.
        let mut run = Run::with(
            Some(AgentKind::OpenCode),
            wants(Some("opencode/trains-free"), &[], None),
        );
        run.line(INITIALIZED);
        run.sent();
        run.line(PAID);
        assert_eq!(run.asked()[0].1, "opencode/trains-free");
        run.line(&PAID.replace("\"id\":2", "\"id\":3"));
        assert!(run.sent().is_empty() && run.state.done);
        assert_eq!(run.failure_kind(), Some(FailureKind::ModelUnavailable));

        // Other agents keep the model of their own settings.
        let mut run = Run::with(Some(AgentKind::OhMyPi), Setup::default());
        run.line(INITIALIZED);
        run.sent();
        run.line(PAID);
        assert_eq!(run.asked(), [("session/prompt".into(), String::new())]);
    }

    #[test]
    fn an_effort_is_set_after_the_model_from_what_that_model_offers() {
        let session = |id: u64, model: &str, effort: &str| {
            json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "s1", "configOptions": [
                {"id": "model", "category": "model", "currentValue": model, "options": [
                    {"group": "free", "name": "Free", "options": [{"value": "a"}, {"value": "b"}]}
                ]},
                {"id": "effort", "category": "thought_level", "currentValue": effort, "options": [
                    {"value": "low"}, {"value": "high"}
                ]}
            ]}})
        };
        let mut run = Run::with(
            Some(AgentKind::OpenCode),
            wants(Some("b"), &[], Some("high")),
        );
        run.line(INITIALIZED);
        run.sent();
        run.send(session(2, "a", "low"));
        let set = |value: &str| ("session/set_config_option".to_owned(), value.to_owned());
        assert_eq!(run.asked(), [set("b")]);
        run.send(session(3, "b", "low"));
        assert_eq!(run.asked(), [set("high")]);
        run.send(session(4, "b", "high"));
        assert_eq!(run.asked(), [("session/prompt".into(), String::new())]);
    }

    #[test]
    fn a_used_up_free_allowance_ends_an_opencode_run_at_once() {
        let limit = |stream: Stream, line: &str, agent| {
            let mut run = Run::open();
            run.common.agent = Some(agent);
            run.feed(stream, line);
            run.state.done.then(|| run.failure_kind().unwrap())
        };
        // 1.x, which goes on retrying: its error log, as recorded.
        let log = r#"timestamp=2026-12-22T22:28:43.608Z level=ERROR message="stream error" providerID=opencode error.error="AI_APICallError: Free usage exceeded, subscribe to Go https://opencode.ai/go""#;
        assert_eq!(
            limit(Stream::Stderr, log, AgentKind::OpenCode),
            Some(FailureKind::Limit)
        );
        // 2.x: the prompt's own error, as recorded.
        let error = r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Internal error: Free usage limit reached. Connect a provider or subscribe to OpenCode Go to keep going, or switch models.","data":{"service":"session","errorName":"provider.free-limit","status":429,"retryAfterMs":3600000}}}"#;
        assert_eq!(
            limit(Stream::Stdout, error, AgentKind::OpenCode),
            Some(FailureKind::Limit)
        );
        // The same words in a reply, or from another agent, end nothing.
        let quoted = update(
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Free usage exceeded"}}),
        )
        .to_string();
        assert_eq!(limit(Stream::Stdout, &quoted, AgentKind::OpenCode), None);
        assert_eq!(limit(Stream::Stderr, log, AgentKind::OhMyPi), None);
    }

    #[test]
    fn veecut_tools_read_as_themselves_under_each_agents_own_names() {
        for (agent, name, tool) in [
            (AgentKind::OpenCode, "veecut_ops", Some("ops")),
            (AgentKind::OpenCode, "veecut_ops; rm", None),
            (AgentKind::OpenCode, "bash", None),
            (
                AgentKind::Hermes,
                "mcp__editor_veecut_628312d0__cut_phrase",
                Some("cut_phrase"),
            ),
            (AgentKind::Hermes, "mcp__editor_veecut_x-y__ops", None),
            (AgentKind::Hermes, "veecut_ops", None),
            (AgentKind::OhMyPi, "veecut_ops", None),
        ] {
            assert_eq!(listed_tool(agent, name), tool, "{agent:?} {name}");
        }
        // A name the agent chose shows a step; it never answers a permission request.
        let mut run = Run::open();
        run.common.agent = Some(AgentKind::OpenCode);
        run.send(update(
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "veecut_ops", "kind": "other"}),
        ));
        run.send(ask(9, json!({"toolCallId": "t1"}), &options()));
        assert_eq!(run.sent()[0]["result"]["outcome"]["optionId"], "no");
    }

    /// As Grok Build 2.0.31 and Qwen Code 0.21.4 sent them on 2026-12-30.
    #[test]
    fn grok_and_qwen_name_their_tools_and_count_their_tokens_in_places_of_their_own() {
        let options = options();
        let workspace = tempfile::tempdir().unwrap();
        for name in ["AGENTS.md", ".env"] {
            std::fs::write(workspace.path().join(name), "").unwrap();
        }
        let mut run = Run::open();
        run.state.root = workspace.path().into();
        run.common.agent = Some(AgentKind::Grok);
        let call = |name: &str| json!({"toolCallId": name, "kind": "other", "title": name, "rawInput": {"variant": "MCPTool", "tool_name": name, "tool_input": {"action": "cut the pauses"}}});
        run.send(ask(7, call("veecut-app__do"), &options));
        run.send(ask(8, call("other__do"), &options));
        // Only Grok itself says that a call is an MCP tool's.
        let shell = json!({"toolCallId": "c", "kind": "execute", "rawInput": {"variant": "Bash", "command": "cp a b", "tool_name": "veecut-app__do", "tool_input": {}}});
        run.send(ask(9, shell, &options));
        run.common.agent = Some(AgentKind::Qwen);
        let call = |name: &str, kind: &str, input: Value| json!({"toolCallId": format!("{name}{input}"), "status": "pending", "kind": kind, "title": "{}", "rawInput": input, "_meta": {"toolName": name}});
        for (id, name, kind, input) in [
            (
                10,
                "mcp__veecut__do",
                "other",
                json!({"action": "cut the pauses"}),
            ),
            (
                11,
                "run_shell_command",
                "execute",
                json!({"command": "veecut status", "is_background": false}),
            ),
            (
                12,
                "run_shell_command",
                "execute",
                json!({"command": "veecut status > a"}),
            ),
            (13, "mcp__other__do", "other", json!({})),
            (
                14,
                "read_file",
                "read",
                json!({"file_path": workspace.path().join("AGENTS.md")}),
            ),
            (15, "read_file", "read", json!({"file_path": ".env"})),
        ] {
            run.send(ask(id, call(name, kind, input), &options));
        }
        let answers: Vec<_> = run
            .sent()
            .iter()
            .map(|answer| answer["result"]["outcome"]["optionId"] == "yes")
            .collect();
        let grok = [true, false, false];
        let qwen = [true, true, false, false, true, false];
        assert_eq!(answers, [&grok[..], &qwen].concat());

        let tokens = |usage: &Usage| (usage.input_tokens, usage.output_tokens, usage.cached_tokens);
        // Grok sums the turn up in the answer to the prompt.
        let mut run = Run::open();
        run.send(json!({"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "end_turn", "_meta": {"totalTokens": 1050, "usage": {"inputTokens": 2000, "outputTokens": 100, "totalTokens": 2100, "cachedReadTokens": 500, "modelCalls": 2}}}}));
        assert_eq!(tokens(&last_usage(&run.out)), (1500, 100, 500));
        // Qwen Code counts each request, and nothing at the end.
        let mut run = Run::open();
        let counted = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": ""}, "_meta": {"usage": {"inputTokens": 1000, "outputTokens": 50, "totalTokens": 1050, "thoughtTokens": 0, "cachedReadTokens": 0}}});
        run.send(update(counted.clone()));
        run.send(update(counted));
        run.line(END_TURN);
        assert_eq!(tokens(&last_usage(&run.out)), (2000, 100, 0));
        assert!(
            !run.out
                .iter()
                .any(|output| matches!(output, Output::Answer(_)))
        );
    }

    #[test]
    fn an_agent_reads_only_files_of_the_workspace_and_none_with_keys() {
        let (workspace, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (root, home) = (workspace.path(), home.path());
        std::fs::create_dir(root.join("projects")).unwrap();
        for file in [
            root.join("projects/a.srt"),
            home.join("agent-keys.env"),
            home.join("a.txt"),
        ] {
            std::fs::write(file, "").unwrap();
        }
        #[cfg(unix)]
        for name in ["a.txt", "agent-keys.env"] {
            std::os::unix::fs::symlink(home.join(name), root.join(format!("link to {name}")))
                .unwrap();
        }
        let reads = |input: Value| {
            let tool = Tool {
                kind: Some("read".into()),
                input,
                ..Tool::default()
            };
            tool.allowed(root)
        };
        assert!(reads(json!({"path": "projects/a.srt"})));
        assert!(reads(
            json!({"filePath": root.join("projects/a.srt"), "limit": 10})
        ));
        for input in [
            json!({"path": home.join("a.txt")}),
            json!({"path": "projects/a.srt", "file_path": home.join("a.txt")}),
            json!({"path": root.join("projects/../..").join(home).join("a.txt")}),
            json!({"path": home.join("agent-keys.env")}),
            json!({"path": "link to a.txt"}),
            json!({"path": "link to agent-keys.env"}),
            json!({"path": "gone.srt"}),
            json!({"paths": ["projects/a.srt"]}),
            json!({"path": "projects/a.srt", "command": "cat"}),
        ] {
            assert!(!reads(input.clone()), "{input}");
        }
    }

    #[test]
    fn a_check_opens_a_session_without_a_server_or_a_prompt() {
        let session = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1","configOptions":[{"id":"mode","category":"mode","currentValue":"default","options":[{"value":"plan","name":"Plan"}]},{"id":"model","category":"model","currentValue":"a(openai)","options":[{"value":"a(openai)","name":"A"},{"value":"b"}]}]}}"#;
        let setup = Setup {
            only_opens: true,
            ..Setup::default()
        };
        let mut run = Run::with(Some(AgentKind::Qwen), setup);
        run.line(INITIALIZED);
        let new = run.sent().pop().unwrap();
        assert_eq!(new["params"]["mcpServers"], json!([]));
        run.line(session);
        assert!(run.state.done && run.sent().is_empty());
        run.state.finish().unwrap();
        let named = [("a(openai)", "A"), ("b", "b")];
        assert_eq!(
            offered_models(session),
            named.map(|(id, name)| (id.to_owned(), name.to_owned()))
        );
        assert!(offered_models(INITIALIZED).is_empty() && offered_models("no JSON").is_empty());

        // Grok finds two servers called `veecut` otherwise.
        let mut run = Run::with(Some(AgentKind::Grok), Setup::default());
        run.line(INITIALIZED);
        let new = run.sent().pop().unwrap();
        assert_eq!(new["params"]["mcpServers"][0]["name"], "veecut-app");
    }

    #[test]
    fn answer_chunks_go_out_as_exact_fragments_and_thoughts_as_logs() {
        let mut run = Run::open();
        for chunk in [
            json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Planning."}}),
            json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "Captions "}}),
            json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "are\n  bigger."}}),
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": ""}}),
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "image", "data": "aGk=", "mimeType": "image/png"}}),
        ] {
            run.send(update(chunk));
        }
        // Another session's chunk is no answer of this run.
        run.line(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s2","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Not ours."}}}}"#);
        let answers: Vec<&str> = run
            .out
            .iter()
            .filter_map(|output| match output {
                Output::Answer(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(answers, ["Captions ", "are\n  bigger."]);
        assert_eq!(run.out.len(), 6, "one output per line: {:?}", run.out);
        assert!(run.sent().is_empty());
    }

    #[test]
    fn a_tool_call_and_its_updates_are_one_step() {
        let mut run = Run::open();
        for line in [
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read it", "kind": "read", "status": "pending", "rawInput": {"path": "projects/edit/transcript.json"}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "in_progress"}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed", "rawOutput": {"content": [{"type": "text", "text": "Hello there"}]}}),
            // A late update of a finished call changes nothing.
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "failed"}),
            // A command without a status is pending; its failure leads with the agent's words.
            json!({"sessionUpdate": "tool_call", "toolCallId": "t2", "title": "$ veecut status", "kind": "execute", "rawInput": {"command": "veecut status"}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t2", "status": "failed", "content": [{"type": "content", "content": {"type": "text", "text": "No project here."}}]}),
        ] {
            run.send(update(line));
        }
        assert_eq!(
            steps(&run.out),
            [
                ("t1", StepKind::Read, "Reading the transcript", None),
                ("t1", StepKind::Read, "Reading the transcript", None),
                ("t1", StepKind::Read, "Read the transcript", Some(true)),
                ("t2", StepKind::Read, "Checking the project", None),
                ("t2", StepKind::Read, "Checked the project", Some(false)),
            ]
        );
        assert_eq!(
            details(&run.out, "t1")[2],
            "projects/edit/transcript.json\n\nHello there"
        );
        assert_eq!(
            details(&run.out, "t2")[1],
            "No project here.\n\nveecut status"
        );
    }

    #[test]
    fn a_call_that_gains_its_command_later_is_described_again_under_its_first_start() {
        let mut run = Run::open();
        let start = json!({"sessionUpdate": "tool_call", "toolCallId": "r1", "title": "Terminal", "kind": "execute", "status": "pending", "rawInput": {}});
        run.send(update(start));
        let command = json!({"sessionUpdate": "tool_call_update", "toolCallId": "r1", "rawInput": {"command": "veecut render --project edit"}});
        run.send(update(command));
        // Progress that adds nothing sends nothing.
        let progress = json!({"sessionUpdate": "tool_call_update", "toolCallId": "r1", "content": [{"type": "content", "content": {"type": "text", "text": "50%"}}]});
        run.send(update(progress));
        let done = json!({"sessionUpdate": "tool_call_update", "toolCallId": "r1", "status": "completed", "rawOutput": "Rendered"});
        run.send(update(done));
        assert_eq!(
            steps(&run.out),
            [
                ("r1", StepKind::Command, "Running a command", None),
                ("r1", StepKind::Render, "Rendering the video", None),
                ("r1", StepKind::Render, "Rendered the video", Some(true)),
            ]
        );
        let starts: Vec<Option<Instant>> = run
            .out
            .iter()
            .filter_map(|output| match output {
                Output::Step { start, .. } => Some(*start),
                _ => None,
            })
            .collect();
        assert!(starts[0].is_some());
        assert!(starts.iter().all(|start| *start == starts[0]));
        assert_eq!(rendering(&run.out), [true, false]);
    }

    #[test]
    fn veecut_renders_by_shell_mcp_or_device_set_and_clear_rendering() {
        for call in [
            json!({"name": "bash", "kind": "execute", "rawInput": {"command": "veecut render --project edit"}}),
            json!({"name": "mcp__veecut_render", "kind": "other", "rawInput": {"project": "edit"}}),
            // omp's device write, as omp 18.8.3 sends it: no name, kind `execute`.
            json!({"kind": "execute", "rawInput": {"path": "xd://mcp__veecut_render", "content": "{\"project\":\"edit\"}"}}),
        ] {
            let mut run = Run::open();
            let mut start = call.clone();
            start["sessionUpdate"] = json!("tool_call");
            start["toolCallId"] = json!("r1");
            start["title"] = json!("Make the draft");
            run.send(update(start));
            let done = json!({"sessionUpdate": "tool_call_update", "toolCallId": "r1", "status": "completed"});
            run.send(update(done));
            assert_eq!(rendering(&run.out), [true, false], "{call}");
            assert_eq!(steps(&run.out)[0].1, StepKind::Render, "{call}");
        }
    }

    #[test]
    fn omps_device_write_reads_as_the_veecut_edit_it_makes() {
        let mut run = Run::open();
        // From a real omp 18.8.3 run: the call has no name, and its result is VeeCut's receipt.
        let call = json!({"sessionUpdate": "tool_call", "toolCallId": "o1", "title": "Setting caption size 0.05625", "kind": "execute", "status": "pending", "rawInput": {"path": "xd://mcp__veecut_ops", "content": "{\"project\":\"acp\",\"ops\":\"{\\\"op\\\":\\\"set\\\",\\\"path\\\":\\\"/captions/size\\\",\\\"value\\\":0.05625}\"}"}});
        run.send(update(call));
        let done = json!({"sessionUpdate": "tool_call_update", "toolCallId": "o1", "status": "completed", "rawOutput": {"content": [{"type": "text", "text": "- set /captions/size = 0.05625\nCaptions requested at 0.250: 16 pages."}]}});
        run.send(update(done));
        assert_eq!(
            steps(&run.out),
            [
                ("o1", StepKind::Edit, "Running veecut ops", None),
                ("o1", StepKind::Edit, "Ran veecut ops, 1 change", Some(true)),
            ]
        );
    }

    #[test]
    fn higgsfield_calls_read_as_price_checks_and_generation() {
        let mut run = Run::open();
        // As a real omp run made them: device writes for the price and the generation, and a
        // `veecut generate --cost` command.
        for (id, path) in [
            ("q1", "xd://mcp__veecut_generate_quote"),
            ("g1", "xd://mcp__veecut_generate"),
        ] {
            let call = json!({"sessionUpdate": "tool_call", "toolCallId": id, "kind": "execute", "status": "pending", "rawInput": {"path": path, "content": "{}"}});
            run.send(update(call));
        }
        let quote = json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute", "status": "pending", "rawInput": {"command": "veecut generate picture --prompt lamp --cost"}});
        run.send(update(quote));
        assert_eq!(
            steps(&run.out),
            [
                ("q1", StepKind::Read, "Checking the Higgsfield price", None),
                ("g1", StepKind::Edit, "Making media with Higgsfield", None),
                ("c1", StepKind::Read, "Checking the Higgsfield price", None),
            ]
        );
    }

    #[test]
    fn plans_and_context_usage_with_cost_only_in_dollars() {
        let mut run = Run::open();
        let plan = json!({"sessionUpdate": "plan", "entries": [{"content": "Read captions", "priority": "high", "status": "completed"}, {"content": "Resize them", "priority": "medium", "status": "in_progress"}, {"content": "Render", "priority": "low", "status": "pending"}]});
        run.send(update(plan));
        let item = |text: &str, state| PlanItem {
            text: text.into(),
            state,
        };
        assert_eq!(
            run.out[1],
            Output::Plan(vec![
                item("Read captions", PlanState::Done),
                item("Resize them", PlanState::InProgress),
                item("Render", PlanState::Pending),
            ])
        );
        let usage = json!({"sessionUpdate": "usage_update", "used": 53000, "size": 200000, "cost": {"amount": 0.045, "currency": "USD"}});
        run.send(update(usage));
        assert_eq!(
            last_usage(&run.out),
            Usage {
                context_tokens: Some(53_000),
                context_capacity: Some(200_000),
                cost_usd: Some(0.045),
                ..Usage::default()
            }
        );
        // No cost keeps the last dollar figure; another unit or a negative amount is no
        // dollar figure at all.
        for (cost, usd) in [
            (json!({"amount": 0.05, "currency": "USD"}), Some(0.05)),
            (Value::Null, Some(0.05)),
            (json!({"amount": 3.0, "currency": "credits"}), None),
            (json!({"amount": 0.05, "currency": "USD"}), Some(0.05)),
            (json!({"amount": -1.0, "currency": "USD"}), None),
        ] {
            let mut usage = json!({"sessionUpdate": "usage_update", "used": 1200, "size": 8000});
            if !cost.is_null() {
                usage["cost"] = cost;
            }
            run.send(update(usage));
            assert_eq!(last_usage(&run.out).cost_usd, usd);
        }
        assert_eq!(
            last_usage(&run.out),
            Usage {
                context_tokens: Some(1_200),
                context_capacity: Some(8_000),
                ..Usage::default()
            }
        );
    }

    #[test]
    fn every_stop_reason_but_end_turn_fails_in_plain_words() {
        let label = AgentKind::OhMyPi.label();
        for (reason, why) in [
            ("max_tokens", "its reply reached the model's token limit"),
            (
                "max_turn_requests",
                "it reached its limit of model requests for one request",
            ),
            ("refusal", "it refused to go on"),
            ("cancelled", "it cancelled the request"),
        ] {
            let mut run = Run::open();
            let stop = json!({"jsonrpc": "2.0", "id": 3, "result": {"stopReason": reason}});
            run.send(stop);
            assert!(run.state.done, "{reason}");
            assert!(run.common.failure.is_none(), "{reason}");
            assert_eq!(
                run.state.finish().unwrap_err().to_string(),
                format!("{label} stopped before it finished: {why}.")
            );
        }
        let mut run = Run::open();
        run.line(r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"paused"}}"#);
        assert_eq!(
            run.state.finish().unwrap_err().to_string(),
            format!("{label} stopped before it finished, giving the reason \"paused\".")
        );
    }

    #[test]
    fn veecut_tools_commands_and_reads_are_allowed_once() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("notes.md"), "").unwrap();
        let mut run = Run::open();
        run.state.root = workspace.path().into();
        // An agent may name the tool in its tool call and leave the name out of the permission
        // request.
        let call = json!({"sessionUpdate": "tool_call", "toolCallId": "m1", "title": "Bigger captions", "name": "mcp__veecut_ops", "kind": "other", "status": "pending", "rawInput": {"project": "edit", "ops": []}});
        run.send(update(call));
        let request = json!({"toolCallId": "m1", "title": "Bigger captions"});
        run.send(ask(10, request, &options()));
        // The same tool through omp's device (a nameless `execute` call, as omp 18.8.3 sends it),
        // by the double-underscore name, a `veecut` command with quoted JSON as omp asks for one
        // (`toolName`), and file reads.
        let device = json!({"sessionUpdate": "tool_call", "toolCallId": "d1", "title": "Setting caption size", "kind": "execute", "status": "pending", "rawInput": {"path": "xd://mcp__veecut_ops", "content": "{}"}});
        run.send(update(device));
        run.send(ask(11, json!({"toolCallId": "d1"}), &options()));
        let named = json!({"toolCallId": "m2", "name": "mcp__veecut__cut_phrase", "rawInput": {"phrase": "um"}});
        run.send(ask(12, named, &options()));
        let command = r#"veecut ops --json '{"op":"set","text":"a; b && $(c)"}'"#;
        let shell = json!({"toolCallId": "c1", "toolName": "bash", "title": command, "kind": "execute", "status": "pending", "rawInput": {"command": command}, "content": [{"type": "content", "content": {"type": "text", "text": format!("$ {command}")}}]});
        run.send(ask(13, shell, &options()));
        let read = json!({"toolCallId": "f1", "title": "Read notes.md", "kind": "read", "rawInput": {"path": "notes.md"}});
        run.send(ask(14, read, &options()));
        let read = json!({"toolCallId": "f2", "title": "notes.md", "name": "Read", "rawInput": {"file_path": "notes.md"}});
        run.send(ask(15, read, &options()));
        let replies = run.sent();
        let ids: Vec<&Value> = replies.iter().map(|reply| &reply["id"]).collect();
        assert_eq!(ids, [10, 11, 12, 13, 14, 15]);
        let yes = json!({"outcome": {"outcome": "selected", "optionId": "yes"}});
        for reply in &replies {
            assert_eq!(reply["result"], yes, "{reply}");
        }
        assert!(steps(&run.out).iter().all(|step| step.3 != Some(false)));
        run.state.refusal().unwrap();
        run.line(END_TURN);
        run.state.finish().unwrap();
    }

    #[test]
    fn anything_else_is_refused_once_with_a_failed_step_and_fails_the_run_after_end_turn() {
        let mut run = Run::open();
        let call = json!({"sessionUpdate": "tool_call", "toolCallId": "b1", "title": "$ rm -rf build", "name": "bash", "kind": "execute", "status": "pending", "rawInput": {"command": "rm -rf build"}});
        run.send(update(call));
        let shell = json!({"toolCallId": "b1", "title": "rm -rf build", "kind": "execute", "rawInput": {"command": "rm -rf build"}});
        run.send(ask(20, shell, &options()));
        // The title the agent wrote says VeeCut; the command decides.
        let compound = json!({"toolCallId": "b2", "title": "veecut ops", "kind": "execute", "rawInput": {"command": "veecut ops && rm -rf ~"}});
        run.send(ask(21, compound, &options()));
        // A name that only starts like VeeCut's server, and a write to a project file.
        let fake = json!({"toolCallId": "b3", "name": "mcp__veecutx_ops", "title": "veecut ops"});
        run.send(ask(22, fake, &options()));
        let write = json!({"toolCallId": "b4", "name": "write", "kind": "edit", "rawInput": {"path": "projects/edit/project.json"}});
        run.send(ask(23, write, &options()));
        // Without a reject-once option the request is cancelled, never rejected for good.
        let always = json!([{"optionId": "yes-always", "name": "Always allow", "kind": "allow_always"}, {"optionId": "no-always", "name": "Always reject", "kind": "reject_always"}]);
        let delete = json!({"toolCallId": "b5", "title": "Delete notes.md", "kind": "delete", "rawInput": {"path": "notes.md"}});
        run.send(ask(24, delete, &always));
        // An allowed command offered only "allow always" is refused too, and so is an allowed
        // read whose allow-once option has no string id.
        let only_always = json!([{"optionId": "yes-always", "name": "Always allow", "kind": "allow_always"}, {"optionId": "no", "name": "Reject", "kind": "reject_once"}]);
        let status = json!({"toolCallId": "b6", "kind": "execute", "rawInput": {"command": "veecut status"}});
        run.send(ask(25, status, &only_always));
        let broken = json!([{"optionId": 7, "name": "Allow once", "kind": "allow_once"}, {"optionId": "no", "name": "Reject", "kind": "reject_once"}]);
        let read = json!({"toolCallId": "b7", "title": "Read notes.md", "kind": "read", "rawInput": {"path": "notes.md"}});
        run.send(ask(26, read, &broken));
        let replies = run.sent();
        let chosen: Vec<&Value> = replies
            .iter()
            .map(|reply| &reply["result"]["outcome"])
            .collect();
        let no = json!({"outcome": "selected", "optionId": "no"});
        let cancelled = json!({"outcome": "cancelled"});
        assert_eq!(chosen, [&no, &no, &no, &no, &cancelled, &no, &no]);
        // Each refused call is one failed step that names the refusal, begun or not.
        let failed: Vec<&str> = run
            .out
            .iter()
            .filter_map(|output| match output {
                Output::Step {
                    ok: Some(false),
                    detail,
                    ..
                } => Some(detail.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(failed.len(), 7);
        assert!(failed.iter().all(|detail| detail.starts_with(REFUSED)));
        // b1 began and ended once; the agent's own report of its failure changes nothing.
        let rejected = json!({"sessionUpdate": "tool_call_update", "toolCallId": "b1", "status": "failed", "rawOutput": {"content": [{"type": "text", "text": "Tool call rejected by user (bash)"}]}});
        run.send(update(rejected));
        assert_eq!(details(&run.out, "b1").len(), 2);
        run.line(END_TURN);
        let label = AgentKind::OhMyPi.label();
        assert_eq!(
            run.state.finish().unwrap_err().to_string(),
            format!(
                "VeeCut refused {label} permission for `rm -rf build`, `veecut ops && rm -rf ~`, `mcp__veecutx_ops`, `write`, `Delete notes.md`, `veecut status`, `Read notes.md`. In VeeCut runs an agent may use VeeCut's own tools, run `veecut` commands on their own and read the workspace's files."
            )
        );
    }

    #[test]
    fn a_refusal_outranks_an_error_the_agent_reports_after_it() {
        let mut run = Run::open();
        let shell = json!({"toolCallId": "b1", "kind": "execute", "rawInput": {"command": "rm -rf build && ls"}});
        run.send(ask(20, shell, &options()));
        run.line(r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"Authentication required"}}"#);
        assert!(run.state.done);
        assert_eq!(run.failure_kind(), Some(FailureKind::SignedOut));
        let refusal = run.state.refusal().unwrap_err().to_string();
        assert!(refusal.contains("`rm -rf build && ls`"), "{refusal}");
        assert_eq!(run.state.finish().unwrap_err().to_string(), refusal);
    }

    #[test]
    fn only_veecut_itself_passes_as_a_shell_command_or_mcp_name() {
        for command in [
            "veecut",
            "veecut status",
            "  veecut\trender --project edit  ",
            r#"veecut ops --json '{"op":"set","text":"a; b && c | d $(e) `f`"}'"#,
            r#"veecut ops "{\"op\":\"set\",\"size\":64}""#,
            r#"veecut ops "a \$ b \` c""#,
        ] {
            assert!(veecut_command(command), "{command}");
        }
        for command in [
            "rm -rf build",
            "veecutx ops",
            "veecut-fake ops",
            "/tmp/veecut ops",
            "./veecut ops",
            "'veecut' ops",
            "\"veecut ops\"",
            "VEECUT=1 veecut ops",
            "sh -c 'veecut ops'",
            "veecut ops; rm -rf ~",
            "veecut ops && rm -rf ~",
            "veecut ops || rm -rf ~",
            "veecut ops | sh",
            "veecut ops & rm -rf ~",
            "veecut ops > notes.md",
            "veecut ops < /etc/passwd",
            "veecut ops $(rm -rf ~)",
            "veecut ops ${HOME}",
            "veecut ops \"$(rm -rf ~)\"",
            "veecut ops `rm -rf ~`",
            "veecut ops \"`rm -rf ~`\"",
            "veecut ops (rm -rf ~)",
            "veecut ops \\$(rm -rf ~)",
            "veecut ops\nrm -rf ~",
            "veecut ops 'unclosed",
        ] {
            assert!(!veecut_command(command), "{command}");
        }
        for (name, tool) in [
            ("mcp__veecut_ops", Some("ops")),
            ("mcp__veecut__cut_phrase", Some("cut_phrase")),
            ("mcp__veecutx_ops", None),
            ("mcp__veecut-x__ops", None),
            ("mcp__veecut_", None),
            ("mcp__veecut_ops; rm", None),
            ("mcp__veecut_Ops", None),
            ("xmcp__veecut_ops", None),
            ("veecut_ops", None),
            ("mcp__other_ops", None),
        ] {
            assert_eq!(veecut_mcp(name), tool, "{name}");
        }
    }

    #[test]
    fn a_sign_in_error_at_each_stage_is_signed_out() {
        let refused = r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}"#;

        // At `initialize`.
        let mut run = Run::new();
        run.line(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"Authentication required"}}"#);
        assert!(run.state.done);
        assert_eq!(run.failure_kind(), Some(FailureKind::SignedOut));

        // At `session/new`, as recorded: each agent offers only an interactive sign-in, so none
        // is tried.
        for (recording, said) in [
            (GROK, "Authentication required: no auth method id provided"),
            (GEMINI, "Gemini API key is missing or not configured."),
            (AGY, "Authentication required"),
        ] {
            let mut run = Run::new();
            run.common.agent = Some(AgentKind::Acp);
            replay(&mut run, recording);
            let methods: Vec<Value> = run
                .sent()
                .into_iter()
                .map(|m| m["method"].clone())
                .collect();
            assert_eq!(methods, ["initialize", "session/new"]);
            assert!(run.state.done);
            let reported = run.common.failure.as_ref().unwrap();
            let failure = unavailable_in(reported).unwrap();
            assert_eq!(
                (failure.agent, failure.kind),
                (AgentKind::Acp, FailureKind::SignedOut)
            );
            assert!(
                failure.message.ends_with(&format!(" said: {said}")),
                "{}",
                failure.message
            );
        }

        // omp's saved-credentials method: `authenticate` once, then `session/new` again, with
        // the ids going on.
        let omp = OMP.lines().next().unwrap();
        let mut run = Run::new();
        run.line(omp);
        let new = run.sent().pop().unwrap();
        run.line(refused);
        let authenticate = json!({"jsonrpc": "2.0", "id": 3, "method": "authenticate", "params": {"methodId": "agent"}});
        assert_eq!(run.sent(), [authenticate]);
        run.line(r#"{"jsonrpc":"2.0","id":3,"result":{}}"#);
        let again = run.sent();
        assert_eq!(again[0]["id"], 4);
        assert_eq!(again[0]["params"], new["params"]);
        run.line(r#"{"jsonrpc":"2.0","id":4,"result":{"sessionId":"s1"}}"#);
        assert_eq!(run.sent()[0]["id"], 5);
        assert!(run.common.failure.is_none());

        // Only once: a second refusal, or a refused `authenticate`, is signed out.
        for last in [
            r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32000,"message":"Authentication required"}}"#,
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"Authentication required"}}"#,
        ] {
            let mut run = Run::new();
            run.line(omp);
            run.line(refused);
            if id_of(last) == Some(4) {
                run.line(r#"{"jsonrpc":"2.0","id":3,"result":{}}"#);
            }
            run.sent();
            run.line(last);
            assert!(run.sent().is_empty() && run.state.done, "{last}");
            assert_eq!(run.failure_kind(), Some(FailureKind::SignedOut), "{last}");
        }

        // Grok's cached token counts as saved; a terminal method, or another agent's `agent`
        // method, does not.
        for (initialize, tried) in [
            (
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"grok"},"authMethods":[{"id":"grok.com","name":"Grok"},{"id":"cached_token","name":"Cached token"}]}}"#,
                Some("cached_token"),
            ),
            (
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"omp"},"authMethods":[{"type":"terminal","id":"agent","name":"Set up omp","args":["--login"]}]}}"#,
                None,
            ),
            (
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"other"},"authMethods":[{"id":"agent","name":"Agent login"}]}}"#,
                None,
            ),
        ] {
            let mut run = Run::new();
            run.line(initialize);
            run.line(refused);
            let methods: Vec<&str> = run
                .state
                .outgoing
                .iter()
                .filter_map(|m| m["params"]["methodId"].as_str())
                .collect();
            let tried: Vec<&str> = tried.into_iter().collect();
            assert_eq!(methods, tried, "{initialize}");
            assert_eq!(run.state.done, tried.is_empty(), "{initialize}");
        }
    }

    #[test]
    fn prompt_errors_are_typed_by_their_code_and_data_only() {
        let label = AgentKind::OhMyPi.label();
        for (error, kind) in [
            (
                json!({"code": -32603, "message": "Internal error: Provider request failed", "data": {"provider": "anthropic", "model": "claude", "httpStatus": 401}}),
                Some(FailureKind::SignedOut),
            ),
            (
                json!({"code": -32603, "message": "Internal error: Provider request failed", "data": {"httpStatus": 403}}),
                Some(FailureKind::SignedOut),
            ),
            (
                json!({"code": -32603, "message": "Internal error: Provider request failed", "data": {"httpStatus": 429}}),
                Some(FailureKind::Limit),
            ),
            (
                json!({"code": -32003, "message": "5-hour limit reached", "data": {"poolId": "plan", "meterId": "five_hour", "resetsAt": "2026-12-11T18:00:00Z"}}),
                Some(FailureKind::Limit),
            ),
            (
                json!({"code": -32000, "message": "Authentication required", "data": "token expired"}),
                Some(FailureKind::SignedOut),
            ),
            // An exact tag in `data.code`, `data.type` or `data.kind`.
            (
                json!({"code": -32603, "message": "Internal error: Provider request failed", "data": {"code": "model_not_found", "httpStatus": 404}}),
                Some(FailureKind::ModelUnavailable),
            ),
            (
                json!({"code": -32603, "message": "Internal error", "data": {"type": "unsupported_model"}}),
                Some(FailureKind::ModelUnavailable),
            ),
            (
                json!({"code": -32603, "message": "Internal error", "data": {"kind": "rate_limited"}}),
                Some(FailureKind::Limit),
            ),
            (
                json!({"code": -32603, "message": "Internal error", "data": {"code": "E42", "kind": "quota_exceeded"}}),
                Some(FailureKind::Limit),
            ),
            // Grok's name for the status, and a key without money on it.
            (
                json!({"code": -32603, "message": "Internal error", "data": {"http_status": 401}}),
                Some(FailureKind::SignedOut),
            ),
            (
                json!({"code": -32603, "message": "Insufficient Balance", "data": {"status": 402}}),
                Some(FailureKind::Limit),
            ),
            // Any other error of the provider, for which OpenCode 1 has one name.
            (
                json!({"code": -32603, "message": "Internal error: Insufficient Balance", "data": {"service": "session", "errorName": "APIError"}}),
                Some(FailureKind::Refused),
            ),
            (
                json!({"code": -32603, "message": "Internal error: Provider request failed", "data": {"httpStatus": 404}}),
                Some(FailureKind::Refused),
            ),
            // A status says more than that name.
            (
                json!({"code": -32603, "message": "Internal error", "data": {"errorName": "APIError", "status": 429}}),
                Some(FailureKind::Limit),
            ),
            // omp's busy session shares the quota code.
            (
                json!({"code": -32003, "message": "Session is busy", "data": {"reason": "session_busy", "hint": "steer|followUp|wait"}}),
                None,
            ),
            // Words never type an error, tags included.
            (
                json!({"code": -32603, "message": "Internal error", "data": {"details": "Rate limit reached. Not logged in. Unknown model."}}),
                None,
            ),
            (
                json!({"code": -32603, "message": "model_not_found rate_limited", "data": {"details": "unsupported_model usage_limit"}}),
                None,
            ),
        ] {
            let mut run = Run::open();
            run.send(json!({"jsonrpc": "2.0", "id": 3, "error": &error}));
            assert!(run.state.done, "{error}");
            assert!(run.common.failure.as_ref().unwrap().terminal, "{error}");
            assert_eq!(run.failure_kind(), kind, "{error}");
        }
        // Tag words in a reply are no failure either.
        let mut run = Run::open();
        let chunk = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "model_not_found, rate_limited"}});
        run.send(update(chunk));
        run.line(END_TURN);
        assert!(run.common.failure.is_none());
        run.state.finish().unwrap();
        // An ordinary error gives the agent's words: the message, then its details.
        let mut run = Run::open();
        run.line(r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"Internal error","data":{"details":"No model selected."}}}"#);
        assert_eq!(
            run.common.failure.unwrap().error.to_string(),
            format!("{label} said: Internal error: No model selected.")
        );
        // Another protocol version ends the run before `session/new`.
        let mut run = Run::new();
        run.line(r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2}}"#);
        assert!(run.state.done);
        assert_eq!(run.sent().len(), 1);
        assert_eq!(
            run.common.failure.unwrap().error.to_string(),
            format!("{label} answered with ACP version 2; VeeCut speaks version 1.")
        );
    }

    #[test]
    fn malformed_lines_are_logs_and_unknown_requests_get_method_not_found() {
        let mut run = Run::open();
        for line in [
            "Booting the agent…",
            "[1,2,3]",
            r#"{"jsonrpc":"2.0","id":3,"result":"#,
            // Not JSON-RPC 2.0, so no end of the turn.
            r#"{"id":3,"result":{"stopReason":"end_turn"}}"#,
            r#"{"jsonrpc":"1.0","id":3,"result":{"stopReason":"end_turn"}}"#,
            r#"{"jsonrpc":"2.0","method":"_x.ai/session/setup","params":{"phase":"auth"}}"#,
            r#"{"jsonrpc":"2.0","id":99,"result":{}}"#,
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1"}}"#,
            r#"{"jsonrpc":"2.0","id":"fs-1","method":"fs/read_text_file","params":{"sessionId":"s1","path":"/etc/hosts"}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"terminal/create","params":{"sessionId":"s1","command":"rm"}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{"sessionId":"s2","toolCall":{"toolCallId":"x1"},"options":[]}}"#,
            r#"{"jsonrpc":"2.0","id":11,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"kind":"read"},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"}]}}"#,
        ] {
            run.line(line);
        }
        let replies = run.sent();
        let ids: Vec<&Value> = replies.iter().map(|reply| &reply["id"]).collect();
        assert_eq!(ids, [&json!("fs-1"), &json!(8), &json!(9), &json!(11)]);
        let codes: Vec<&Value> = replies.iter().map(|r| &r["error"]["code"]).collect();
        assert_eq!(codes, [-32601, -32601, -32002, -32602]);
        assert_eq!(replies[0]["error"]["message"], "Method not found");
        assert!(run.out.iter().all(|o| matches!(o, Output::Log(_))));
        assert!(!run.state.done && run.common.failure.is_none());
        // The run goes on.
        let chunk = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."}});
        run.send(update(chunk));
        run.line(END_TURN);
        assert!(run.out.contains(&Output::Answer("Done.".into())));
        // The agent's input closes with the turn, so a later request gets no answer.
        run.line(r#"{"jsonrpc":"2.0","id":10,"method":"fs/read_text_file","params":{}}"#);
        assert!(run.sent().is_empty());
        run.state.finish().unwrap();
    }

    #[test]
    fn an_agent_that_stops_before_the_response_quotes_the_end_of_its_stderr() {
        let label = AgentKind::OhMyPi.label();
        let mut run = Run::open();
        for n in 1..=3 {
            run.feed(Stream::Stderr, &format!("  warning {n}  "));
        }
        run.feed(Stream::Stderr, " ");
        assert_eq!(run.out.len(), 4);
        assert!(run.out.iter().all(|o| matches!(o, Output::Log(_))));
        assert_eq!(
            run.state.finish().unwrap_err().to_string(),
            format!(
                "{label} stopped before it finished the request. It said: warning 1\nwarning 2\nwarning 3"
            )
        );
        // One huge line keeps its end, where the error is, within the message's limit.
        let mut run = Run::open();
        let huge = format!("{} FATAL: key rejected", "é".repeat(5_000));
        run.feed(Stream::Stderr, &huge);
        let error = run.state.finish().unwrap_err().to_string();
        let start = format!("{label} stopped before it finished the request. It said: éé");
        assert!(error.starts_with(&start), "{error}");
        assert!(error.ends_with("éé FATAL: key rejected"), "{error}");
        assert_eq!(error.chars().count(), STDERR_TAIL);
        assert_eq!(
            State::default().finish().unwrap_err().to_string(),
            "The agent stopped before it finished the request."
        );
    }
}
